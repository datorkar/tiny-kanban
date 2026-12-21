// Checks the Jira sync in src/index.html against a pretend Jira, in Chromium.
//   npm run test:jira      (needs Playwright, like scripts/screenshots.cjs)
// The Rust side, which decides what may be sent at all, has its own tests:
//   cargo test (in src-tauri)
const path = require('path'), { chromium } = require('playwright');
const PAGE = 'file://' + path.join(__dirname, '../src/index.html');

const mock = () => {
  const me = { key: 'U1', name: 'me', displayName: 'Me' }, bob = { key: 'U2', name: 'bob', displayName: 'Bob' };
  const issue = (key, summary, st, assignee) => ({ key, fields: { summary, status: { id: st }, assignee } });
  const J = window.J = {
    me, bob, issue, delay: 5, fail: null, log: [], worklogs: {}, type: 'kanban', sprints: [{ id: 1 }],
    cols: [['To Do', '1'], ['In Progress', '3'], ['Done', '9']],
    allowed: { 1: ['3'], 3: ['9', '1'], 9: ['3'] },
    issues: [issue('ABC-1', '[Web] Fix the login button not working on Safari', '1', me), issue('ABC-2', 'Add dark mode to settings', '3', me), issue('ABC-3', "Bob's own thing", '3', bob)],
    writes: () => J.log.filter(l => !l.startsWith('GET')),
  };
  const no = msg => { throw { kind: 'no', msg } };
  const answer = (method, url, body) => {
    const u = new URL(url, 'http://x'), p = u.pathname, at = +u.searchParams.get('startAt') || 0;
    const page = (key, all) => ({ [key]: all.slice(at, at + 50), total: all.length, startAt: at });
    if (p === '/rest/api/2/myself') return me;
    if (p === '/rest/api/2/status') return [['1', 'new'], ['3', 'indeterminate'], ['9', 'done']].map(([id, key]) => ({ id, statusCategory: { key } }));
    if (p === '/rest/agile/1.0/board') return page('values', J.boards || [{ id: 7, name: 'Team board' }, { id: 8, name: 'Another board' }]);
    if (/board\/\d+$/.test(p)) return { type: J.type };
    if (p.endsWith('/configuration')) return { columnConfig: { columns: J.cols.map(([name, id]) => ({ name, statuses: [{ id }] })) } };
    if (p.endsWith('/sprint')) return { values: J.sprints, isLast: true };
    if (/board\/\d+(\/sprint\/\d+)?\/issue$/.test(p)) return page('issues', J.issues.filter(i => !u.searchParams.get('jql')?.includes('currentUser()') || i.fields.assignee === me));
    const m = p.match(/issue\/([\w-]+)\/(\w+)$/), is = m && J.issues.find(i => i.key === m[1]);
    if (!is) no('nope');
    if (method === 'POST' && is.fields.assignee !== me) no('not yours'); // as the Rust side does
    if (m[2] === 'transitions') {
      if (method === 'GET') return { transitions: J.allowed[is.fields.status.id].map(t => ({ id: 't' + t, to: { id: t } })) };
      const to = JSON.parse(body).transition.id.slice(1);
      if (!J.allowed[is.fields.status.id].includes(to)) no('not from here');
      is.fields.status.id = to; return '';
    }
    const w = J.worklogs[is.key] ||= [];
    if (method === 'GET') return { worklogs: w };
    if (J.noLog === is.key) no('worklogs are closed');
    w.push(JSON.parse(body));
    if (J.lost) { J.lost = false; throw { kind: 'net', msg: "Jira didn't answer in time" } }
    return {};
  };
  window.store = JSON.parse(localStorage.getItem('store') || '{}');
  window.__TAURI__ = {
    core: { invoke: async (cmd, a = {}) => {
      if (cmd === 'jira') {
        J.log.push(a.method + ' ' + a.path);
        await new Promise(r => setTimeout(r, J.delay));
        if (J.fail) throw J.fail;
        const r = answer(a.method, a.path, a.body); return r === '' ? '' : JSON.stringify(r);
      }
      if (cmd === 'jira_account') return J.out ? null : ['https://jira.example/jira', ''];
      if (cmd === 'jira_disconnect') { J.out = true; return }
      if (cmd === 'save') { store[a.board] = a.data; localStorage.setItem('store', JSON.stringify(store)); return }
      if (cmd === 'load') return [a.board || '', store[a.board || ''] || '', null];
      if (cmd === 'boards') return Object.keys(store).filter(Boolean);
      if (cmd === 'autostart') return false;
      return null;
    } },
    event: { listen: async () => () => {} },
    window: { getCurrentWindow: () => ({ close() {}, minimize() {}, onCloseRequested() {} }) },
  };
};

let failed = 0;
const checker = out => (what, got, want) => {
  const ok = JSON.stringify(got) === JSON.stringify(want);
  if (!ok) failed++;
  out.push(`${ok ? 'ok  ' : 'FAIL'} ${what}${ok ? '' : `\n       got  ${JSON.stringify(got)}\n       want ${JSON.stringify(want)}`}`);
};

// Each test gets its own page, linked to the board (unless link is false).
const tests = [];
const test = (name, run, opts = {}) => tests.push({ name, run, opts });
const H = 3600e3;

test('linking', async (p, h, is) => {
  is('only mine by default', await h.board(), 'To Do:ABC-1 | In Progress:ABC-2 | Done:');
  is('short titles', await p.evaluate(() => byKey('ABC-1').firstChild.textContent), 'Fix login button working');
  is('whole summary on hover', await p.evaluate(() => byKey('ABC-1').firstChild.title), 'ABC-1: [Web] Fix the login button not working on Safari');
  is('in progress columns track time', await p.evaluate(() => [...B.children].map(c => c.dataset.track)), ['', '1', '']);
  await p.evaluate(() => { openFilter(); flIn.value = 'safari'; applyFilter() });
  is('filter finds words of the summary', await p.textContent('#flN'), '1 of 2');
});
test('moving', async (p, h, is) => {
  await h.move('ABC-1', 1); await h.wait();
  is('moves the issue', [await h.status('ABC-1'), await h.writes()], ['3', ['POST /rest/api/2/issue/ABC-1/transitions']]);
  await p.evaluate(() => undo()); await h.wait();
  is('undo moves it back', [await h.status('ABC-1'), await h.board()], ['1', 'To Do:ABC-1 | In Progress:ABC-2 | Done:']);
  await h.move('ABC-1', 2); await h.wait();
  is('refused: goes back', [await h.board(), await p.textContent('#msg')], ['To Do:ABC-1 | In Progress:ABC-2 | Done:', "Jira doesn't allow moving ABC-1 to Done"]);
  await p.evaluate(() => { J.delay = 80 });
  await h.move('ABC-1', 1); await h.wait(30); await h.move('ABC-1', 2); await h.wait(900);
  is('two quick moves arrive in order', [await h.status('ABC-1'), await h.board()], ['9', 'To Do: | In Progress:ABC-2 | Done:ABC-1']);
});
test('refused while busy', async (p, h, is) => {
  await p.evaluate(() => { J.delay = 150; J.issues.push(J.issue('ABC-4', 'Fourth thing', '1', J.me)) }); await h.pull(900);
  await h.move('ABC-1', 2);
  await p.evaluate(() => { const t = byKey('ABC-2').firstChild; edit(t); t.textContent = 'half typed' }); await h.wait(500);
  is('keeps what you are typing', await p.evaluate(() => [document.activeElement.textContent, byKey('ABC-2').isConnected]), ['half typed', true]);
  is('and puts the card back in its place', await h.board(), 'To Do:ABC-1,ABC-4 | In Progress:ABC-2 | Done:');
});
test("other people's issues", async (p, h, is) => {
  await p.evaluate(() => { jcfg.mine = false }); await h.pull();
  is('are shown', await h.board(), 'To Do:ABC-1 | In Progress:ABC-2,ABC-3 | Done:');
  is('and never run a clock', await p.evaluate(() => [byKey('ABC-3').dataset.since, byKey('ABC-3').classList.contains('run')]), [undefined, false].map(x => x ?? null));
  await h.move('ABC-3', 2); await h.wait();
  is('and never move', [await h.board(), await h.writes()], ['To Do:ABC-1 | In Progress:ABC-2,ABC-3 | Done:', []]);
  await p.evaluate(() => { jcfg.mine = true }); await h.pull();
  is('and leave no trace in the archive', [await h.board(), await p.evaluate(() => archive.length)], ['To Do:ABC-1 | In Progress:ABC-2 | Done:', 0]);
});
test('asking before logging', async (p, h, is) => {
  const ask = () => p.evaluate(() => LG.hidden ? null : [document.getElementById('lgT').textContent, lgIn.value, document.getElementById('lgN').textContent]);
  const spent = () => p.evaluate(() => Object.entries(J.worklogs).map(([k, w]) => k + ':' + w.map(x => x.timeSpentSeconds / 60)).join(' '));
  await p.evaluate(() => { jcfg.log = true; J.issues.push(J.issue('ABC-4', 'Fourth thing', '9', J.me)) }); await h.pull();
  await p.evaluate(() => { byKey('ABC-1').dataset.ms = 90 * 60e3; byKey('ABC-4').dataset.ms = 60 * 60e3; sync() }); await h.wait(1800);
  is('shows the time, sends nothing', [await ask(), await h.writes()], [['ABC-1 Fix login button working', '1h 30m', '1 more'], []]);
  await p.fill('#lgIn', 'soon'); await p.click('#lgGo');
  is('not a time: not sent', [(await ask())[1], await h.writes()], ['soon', []]);
  await p.fill('#lgIn', '45m'); await h.pull(); await p.evaluate(() => { sync() }); await h.wait(1700);
  is('a sync keeps what you typed', (await ask())[1], '45m');
  await p.click('#lgGo'); await h.wait();
  is('logs what you typed, asks about the next', [await spent(), await ask()], ['ABC-1:45', ['ABC-4 Fourth thing', '1h', '']]);
  await p.click('#lgNo'); await p.evaluate(() => { sync() }); await h.wait(1800);
  is("don't log: not sent, not asked again", [await spent(), await ask()], ['ABC-1:45', null]);
  await p.evaluate(() => { byKey('ABC-1').dataset.ms = 100 * 60e3; sync() }); await h.wait(1700);
  is('only the new time is asked about', (await ask())[1], '10m');
  await p.click('#lgX'); await p.evaluate(() => { sync() }); await h.wait(1700);
  is('later: quiet for now', await ask(), null);
  await p.evaluate(() => { byKey('ABC-1').dataset.ms = 105 * 60e3; sync() }); await h.wait(1700);
  is('until more is tracked', (await ask())[1], '15m');
  await h.move('ABC-1', 1); await h.wait(1800);
  is('running again: the question goes', await ask(), null);
  is('ways to write time', await p.evaluate(() => ['1h 30m', '1h30', '1.5h', '1,5 h', '90', '90m', '2h', '', 'x', '0', '-5'].map(parseSpent)), [90, 90, 90, 90, 90, 90, 120, 0, 0, 0, 0]);
});
test('linking makes a board of its own', async (p, h, is) => {
  const pick = async t => { await p.evaluate(() => { if (st.hidden) cg.onclick(); st.scrollTop = 0 }); await h.wait(); await p.click('#jiBd + .pk'); await p.locator('.pm button', { hasText: t }).click(); await h.wait(700) };
  await pick('Team board');
  is('named after it, with its columns', [await p.evaluate(() => board), await h.board()], ['Team board', 'To Do:ABC-1 | In Progress:ABC-2 | Done:']);
  is('the old one is untouched', await p.evaluate(() => { const d = JSON.parse(store['']); return [d.jira || null, d.cols.map(c => c.name + ':' + c.cards.map(x => x.t))] }), [null, ['Mine:Buy milk', 'Other:']]);
  await p.evaluate(() => openBoard('')); await h.wait(); await pick('Team board');
  is('again: opens the same one', await p.evaluate(() => [board, Object.keys(store).sort()]), ['Team board', ['', 'Team board']]);
  await p.evaluate(() => { store['Another board'] = '{"cols":[]}' }); await pick('Another board');
  is('a name in use for something else is left alone', await p.evaluate(() => [board, store['Another board']]), ['Another board (2)', '{"cols":[]}']);
}, { board: { cols: [{ name: 'Mine', cards: [{ t: 'Buy milk' }] }, { name: 'Other', cards: [] }] } });
test('logging time', async (p, h, is) => {
  await p.evaluate(() => setInterval(() => { if (jAsk) answerAsk(true) }, 50)); // says yes to everything
  const logged = () => p.evaluate(() => Object.entries(J.worklogs).map(([k, w]) => k + ':' + w.map(x => x.timeSpentSeconds / 60)).join(' '));
  const ms = (k, v) => p.evaluate(([k, v]) => { byKey(k).dataset.ms = v; sync() }, [k, v]);
  await p.evaluate(() => { jcfg.log = true }); await ms('ABC-1', H); await h.wait(1800);
  is('an hour', await logged(), 'ABC-1:60');
  await p.evaluate(() => { openTimer(byKey('ABC-1'), byKey('ABC-1')); document.getElementById('tmReset').click() });
  await p.evaluate(() => undo()); await h.wait(1800);
  is('reset, then undo: not logged twice', [await p.evaluate(() => +byKey('ABC-1').dataset.ms), await logged()], [H, 'ABC-1:60']);
  await p.evaluate(() => { openTimer(byKey('ABC-1'), byKey('ABC-1')); document.getElementById('tmReset').click() });
  await ms('ABC-1', 5 * 60e3); await h.wait(1800);
  is('after a reset, new time counts from zero', await logged(), 'ABC-1:60,5');
  await p.evaluate(() => { const b = jcfg.board; jcfg = null; sync(); jcfg = { board: b, mine: true, log: true, cols: [] }; jiraFresh(); sync() }); await h.pull(); await h.wait(1800);
  is('unlinked and linked again: not logged twice', await logged(), 'ABC-1:60,5');
  await p.evaluate(() => { J.lost = true }); await ms('ABC-1', 15 * 60e3); await h.wait(1800);
  await p.evaluate(() => { jBackoff = 0; jiraLog() }); await h.wait(300);
  is('no answer, but it arrived: not sent again', [await logged(), await p.evaluate(() => Object.keys(jPend).length)], ['ABC-1:60,5,10', 0]);
});
test('one issue refusing time', async (p, h, is) => {
  await p.evaluate(() => setInterval(() => { if (jAsk) answerAsk(true) }, 50));
  await p.evaluate(() => { J.noLog = 'ABC-1'; J.issues.push(J.issue('ABC-4', 'Fourth', '9', J.me)) }); await h.pull();
  await p.evaluate(() => { jcfg.log = true; byKey('ABC-1').dataset.ms = byKey('ABC-4').dataset.ms = 36e5; sync() }); await h.wait(1900);
  is("doesn't hold up the others", await p.evaluate(() => Object.keys(J.worklogs).filter(k => J.worklogs[k].length)), ['ABC-4']);
});
test('sync leaves the page alone', async (p, h, is) => {
  await p.evaluate(() => { B.children[0].querySelector('.add').focus() }); await p.keyboard.type('half'); await h.pull(); await p.keyboard.type(' a card');
  is('typing a new card goes on', await p.evaluate(() => document.activeElement.value), 'half a card');
});
test('changing boards during a sync', async (p, h, is) => {
  await p.evaluate(() => { J.delay = 150; jiraPull(); setTimeout(() => { const c = { ...jcfg, board: '8', cols: [] }; jcfg = c; jiraFresh(); J.issues = [J.issue('XYZ-1', 'Other board', '1', J.me)]; jiraPull(true) }, 60) }); await h.wait(1200);
  is('the new one syncs right away', await h.board(), 'To Do:XYZ-1 | In Progress: | Done:');
});
test('when Jira says no', async (p, h, is) => {
  const asked = () => p.evaluate(() => J.log.length);
  await p.evaluate(() => { J.fail = { kind: 'login', msg: 'bad password' } }); await h.pull();
  const n = await asked(); await p.evaluate(() => { jcfg.synced = 0; for (let i = 0; i < 5; i++) dispatchEvent(new Event('focus')) }); await h.wait();
  is('a refused login is not tried again by itself', (await asked()) - n, 0);
  is('and shows', await p.evaluate(() => document.body.classList.contains('jbad')), true);
  await p.evaluate(() => { J.fail = null }); await h.pull();
  is('until you press sync', await p.evaluate(() => [jStop, document.body.classList.contains('jbad')]), [false, false]);
  await p.evaluate(() => { J.fail = { kind: 'net', msg: 'offline' } }); await h.pull();
  is('a failed sync changes nothing', await h.board(), 'To Do:ABC-1 | In Progress:ABC-2 | Done:');
});
test('disconnecting', async (p, h, is) => {
  await p.click('#cg'); await p.click('#jiOut'); await h.wait(); await p.keyboard.press('Escape');
  await h.move('ABC-1', 2); await h.wait();
  is('cards move freely, nothing is sent', [await h.board(), await h.writes()], ['To Do: | In Progress:ABC-2 | Done:ABC-1', []]);
});
test('odd boards', async (p, h, is) => {
  await p.evaluate(() => { J.cols = [['Done', '1'], ['Done', '3'], ['Later', '9']]; J.issues = Array.from({ length: 230 }, (_, i) => J.issue('ABC-' + i, 'Issue number ' + i, i % 2 ? '1' : '3', J.me)) }); await h.pull(700);
  is('two columns with one name, 230 issues', await p.evaluate(() => [...B.children].map(c => colName(c) + ':' + c.querySelectorAll('.card').length)), ['Done:115', 'Done (2):115', 'Later:0']);
  await p.evaluate(() => { J.type = jcfg.type = 'scrum'; J.sprints = [] }); await h.pull();
  is('no active sprint: cards stay', await p.evaluate(() => B.querySelectorAll('.card').length), 230);
  const n = await p.evaluate(() => { J.boards = Array.from({ length: 1300 }, (_, i) => ({ id: i, name: 'Board ' + i })); return jiraBoards().then(l => l.length) });
  is('a company with 1300 boards: the first 1000', n, 1000);
});
test('older test boards', async (p, h, is) => {
  is('logged time is kept', await p.evaluate(() => [jLogged, jcfg.logged === undefined]), [{ 'ABC-1': H }, true]);
}, { board: { cols: [], jira: { board: '7', name: 'Team board', mine: true, log: true, cols: [], logged: { 'ABC-1': H } } } });

(async () => {
  const b = await chromium.launch();
  // All at the same time, each in a browser context of its own.
  await Promise.all(tests.map(async ({ name, run, opts }) => {
    const ctx = await b.newContext({ viewport: { width: 720, height: 440 } }), p = await ctx.newPage(), errs = [], out = ['\n' + name], is = checker(out);
    p.on('pageerror', e => errs.push(e.message));
    await p.addInitScript(mock);
    await p.addInitScript(b => { if (!localStorage.getItem('store')) store[''] = b }, JSON.stringify(opts.board || { cols: [], jira: { board: '7', name: 'Team board', mine: true, log: false, cols: [] } }));
    await p.goto(PAGE);
    const h = {
      wait: (ms = 250) => p.waitForTimeout(ms),
      pull: async (ms = 250) => { await p.evaluate(() => jiraPull(true)); await p.waitForTimeout(ms) },
      move: (k, col) => p.evaluate(([k, col]) => { B.children[col].querySelector('.list').append(byKey(k)); sync() }, [k, col]),
      board: () => p.evaluate(() => [...B.children].map(c => colName(c) + ':' + [...c.querySelectorAll('.card')].map(x => x.dataset.k).join()).join(' | ')),
      status: k => p.evaluate(k => J.issues.find(i => i.key === k).fields.status.id, k),
      writes: () => p.evaluate(() => J.writes()),
    };
    await h.wait(400);
    try { await run(p, h, is) } catch (e) { failed++; out.push('FAIL ' + e.message) }
    is('no page errors', errs, []);
    await ctx.close();
    console.log(out.join('\n'));
  }));
  await b.close();
  console.log(failed ? `\n${failed} failed` : '\nAll passed');
  process.exit(failed ? 1 : 0);
})();
