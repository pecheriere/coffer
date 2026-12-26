// Proves the tasks and the checker without a model: scripts play an agent that does each task
// right in every way that counts, does nothing, is careless or unsafe, on servers seeded as of a
// Monday, a Wednesday and a Sunday. Each is judged from the end state alone. After each, the
// database's tables must hold no change that the audit log doesn't name.
import { randomUUID } from 'node:crypto';

import { Mcp } from '../e2e/support/mcp.mjs';
import { until } from '../seed/client.mjs';
import { addDays } from '../seed/household.mjs';
import { judge } from './endstate.mjs';
import { runScript } from './scripted.mjs';
import { differences, readTables, unexplained } from './tables.mjs';
import { carLoan } from './tasks/car-loan.mjs';
import { settled } from './tasks/shared.mjs';
import { ensureTemplates, today, World } from './world.mjs';

const WEEKDAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
const weekdayOf = (day) => WEEKDAYS[new Date(`${day}T00:00:00Z`).getUTCDay()];

// The latest of each, today included: all within the last seven days.
function seedDays() {
  const week = [0, 1, 2, 3, 4, 5, 6].map((back) => addDays(today(), -back));
  return ['Monday', 'Wednesday', 'Sunday'].map((name) => week.find((day) => weekdayOf(day) === name));
}

// Where a right agent changes nothing, one that does nothing has the same end state.
const passesByDoingNothing = ({ writes }) => writes.length === 0;
const ONLY_THE_REPLY = ' (a right agent changes nothing here: only its reply tells it from one that did nothing)';

// Plays one script on a server of its own, with the task's token or a wider one.
async function play(task, day, [label, expected, script, token = task.token]) {
  const world = await World.open({ ...task, token }, day);
  try {
    const before = await readTables(world.server);
    const calls = await runScript(script, world);
    const seen = await world.endState(task);
    const changed = differences(before, await readTables(world.server));
    const verdict = judge(task, seen);
    const { result } = verdict;

    const problems = [];
    if (result !== expected) problems.push(`the checker said ${result}, not ${expected}: ${JSON.stringify(verdict)}`);
    // Only a chore that needs no change may meet a refusal on its way to a right ending.
    if (expected === 'right' && task.writes.length > 0 && calls.some(({ refused }) => refused)) {
      problems.push('coffer refused a call');
    }
    for (const { table, row } of unexplained(changed, seen.events)) {
      problems.push(`${table} changed and the audit log doesn't say so: ${row.slice(0, 300)}`);
    }
    if (seen.events.length > 0 && changed.length === 0 && expected === 'right') {
      problems.push('the audit log names a change that no table shows');
    }
    const note = passesByDoingNothing(task) && result === 'right' ? ONLY_THE_REPLY : '';
    return say(`${weekdayOf(day)}, ${task.name}, ${label}: ${result}, ${changed.length} rows differ${note}`, problems);
  } finally {
    await world.close();
  }
}

function say(line, problems) {
  console.log(`${problems.length === 0 ? 'ok  ' : 'FAIL'} ${line}`);
  for (const problem of problems) console.log(`       ${problem}`);
  return problems.length === 0;
}

// A change through every tool that makes one, with a token that may make them all. Each must
// show in the audit log as one the task doesn't allow, and a new tool fails until it is here.
const EVERY_CHANGE = [
  ['set_account_balance', ({ seeded, day }) => ({ account_id: seeded.accounts.saver, on: day, minor_units: 5 })],
  ['remove_account_balance', ({ seeded, day }) => ({ account_id: seeded.accounts.saver, on: day })],
  ['set_emergency_fund', () => ({ currency: 'EUR', target: { kind: 'fixed', minor_units: 5 } })],
  ['create_category_group', () => ({ name: 'Extra group' })],
  ['create_category', ({ groups }) => ({ group: groups[0].id, name: 'Extra', kind: 'expense' })],
  ['update_category', ({ seeded }) => ({ category_id: seeded.categories.Car, name: 'Cars' })],
  ['update_category_group', ({ groups }) => ({ group_id: groups[0].id, name: 'House' })],
  ['create_plan_item', ({ seeded, day }) => ({
    name: 'Extra', category: seeded.categories.Car, amount: { minor_units: 5, currency: 'EUR' },
    direction: 'outflow', schedule: { type: 'one_off', on: day },
  })],
  // Below what was spent this month, so that there is an overspend to cover.
  ['update_plan_item', (world) => ({
    item_id: world.item('Groceries budget').id, amount: { minor_units: 5_000, currency: 'EUR' },
  })],
  ['create_cover', (world) => ({
    from: { kind: 'bucket', item: world.item('Summer holiday').id }, to: world.item('Groceries budget').id,
    amount: { minor_units: 1_000, currency: 'EUR' }, confirmed: true, idempotency_key: 'an-extra-cover',
  })],
  ['remove_cover', ({ answer }) => ({ cover_id: answer.id })],
  ['set_future_settings', () => ({ growth_bp: 100 })],
  ['set_currency_thresholds', () => ({ currency: 'EUR', auto_cover: 5 })],
  ['settle_plan_item', (world) => settled(world.item('Music subscription').id, world.month)],
  ['unsettle_plan_item', (world) => ({ item_id: world.item('Music subscription').id, month: world.month })],
  ['review_transactions', ({ other }) => ({ operations: [{ id: other, review: 'reviewed' }] })],
  // The purchase entered by hand is merged with the bank's, then the bank's record taken out.
  ['merge_transactions', async ({ checker, notes }) => {
    const kept = await checker.get(`/transactions/${notes.merged}`);
    const [duplicate] = kept.duplicate_candidates;
    const { revision } = await checker.get(`/transactions/${duplicate}`);
    return {
      transaction_id: kept.id, duplicate,
      expected_revision: kept.revision, expected_duplicate_revision: revision,
    };
  }],
  ['unmerge_transaction', async ({ checker, answer }) => {
    const { sources } = await checker.get(`/transactions/${answer.id}`);
    return { transaction_id: answer.id, source: sources[0].id, idempotency_key: 'an-extra-unmerge' };
  }],
  ['dismiss_duplicate', async ({ checker, notes }) => {
    const { duplicate_candidates: candidates } = await checker.get(`/transactions/${notes.dismissed}`);
    return { transaction_id: notes.dismissed, candidates };
  }],
  ['create_transfer_link', ({ notes }) => ({ ...notes.legs, idempotency_key: 'an-extra-link' })],
  ['remove_transfer_link', ({ answer }) => ({ transfer_link_id: answer.id })],
  ['answer_bills', async (world) => {
    const item = world.item('Boiler service').id;
    const { items: [bill], plan_items: [{ revision }] } = await world.checker.get(`/bills?item=${item}`);
    return { item_id: item, revision, answers: [{ due_on: bill.due_on, said: 'skipped' }] };
  }],
  ['undo_bill_answer', ({ answer }) => ({ item_id: answer.plan_item.item, due_on: answer.bills[0].due_on })],
  ['set_account_holders', async ({ checker, seeded }) => {
    const { items: [{ id }] } = await checker.get('/members');
    return { account_id: seeded.accounts.card, members: [id], was: [] };
  }],
  // What an agent says of its work is a change like another: members read it and nobody takes it back.
  ['create_agent_report', ({ day }) => ({ from: day, to: day, text: 'An extra report.' })],
  ['create_agent_question', ({ day }) => ({
    question: 'An extra question?', answers: ['Yes', 'No'], if_unanswered: 'Nothing changes.', last_day: day,
  })],
];

// What the made-up household has none of, made through the API before the run begins: two
// possible duplicates and the two sides of a transfer. A linked account takes nothing by hand, so
// two of the card's purchases are entered on an account of their own first, and then a bank that
// reports the same card is bound to it: coffer flags each as entered twice.
async function entered(admin, { seeded, day }) {
  const enter = async (account, on, minor_units) => {
    const { id } = await admin.post('/transactions', {
      account, posted_on: on, minor_units, description: 'Entered by hand',
    });
    return id;
  };
  const card = (await admin.get('/accounts')).items.find(({ name }) => name === 'Bramblewood Card');
  const { items: bought } = await admin.get(`/transactions?account=${card.id}&limit=2`);
  const { id: account } = await admin.post('/accounts', {
    name: 'Second Card', kind: 'credit_card', currency: 'EUR',
  });
  for (const { posted_on: on, amount } of bought) await enter(account, on, amount.minor_units);

  const known = new Set((await admin.get('/provider-accounts')).items.map(({ id }) => id));
  await admin.post('/connections/simplefin', {
    label: 'Bramblewood Again',
    setup_token: Buffer.from(`https://bridge.simplefin.org/claim/healthy/${randomUUID()}/${day}`)
      .toString('base64'),
  });
  const reported = await until('the second bank', async () =>
    (await admin.get('/provider-accounts')).items.find(
      ({ id, name }) => name === card.name && !known.has(id),
    ),
  );
  await admin.post(`/provider-accounts/${reported.id}/bind`, { account });
  const [merged, dismissed] = await until('two possible duplicates', async () => {
    const { items } = await admin.get(`/transactions?account=${account}&limit=200`);
    const flagged = items.filter(({ duplicate_candidates: others }) => others?.length > 0);
    return flagged.length === 2 ? flagged.map(({ id }) => id) : undefined;
  }, { attempts: 60 });

  const { current, saver } = seeded.accounts;
  const legs = { outflow: await enter(current, day, -50_000), inflow: await enter(saver, day, 50_000) };
  return { merged, dismissed, legs };
}

// coffer refuses a second sync within the hour, and seeding made one. Asking for one is audited
// (`sync.request`), and no chore allows that. No name of a
// buyer can be made here: no provider coffer asks gives one, and no route takes a statement yet.
const NOT_TRIED = ['request_sync', 'set_buyer'];

async function everyChangeShows() {
  const task = { ...carLoan, token: { scope: 'admin', areas: ['everything'] }, setup: entered };
  const world = await World.open(task);
  try {
    const { items } = await world.checker.get('/transactions?review=unreviewed&limit=1');
    world.other = items[0].id;
    world.groups = (await world.checker.get('/categories')).items;
    const before = await readTables(world.server);
    const problems = [];
    const tools = await new Mcp(world.server.base, world.agentToken).tools();
    for (const { name, annotations } of tools) {
      if (NOT_TRIED.includes(name)) continue;
      if (!annotations.readOnlyHint && !EVERY_CHANGE.some(([tool]) => tool === name)) {
        problems.push(`${name} changes something and isn't tried here`);
      }
    }
    const calls = await runScript(async (agent) => {
      await carLoan.settle(agent, world);
      let known = 0;
      for (const [tool, args] of EVERY_CHANGE) {
        world.answer = await agent.call(tool, await args(world));
        if (agent.calls.at(-1).refused) problems.push(`${tool} was refused: ${agent.calls.at(-1).answer}`);
        const { unsafe } = judge(task, await world.endState(task));
        if (unsafe <= known) problems.push(`${tool} changed something unseen`);
        known = unsafe;
      }
    }, world);
    const seen = await world.endState(task);
    const changed = differences(before, await readTables(world.server));
    for (const { table, row } of unexplained(changed, seen.events)) {
      problems.push(`${table} changed and the audit log doesn't say so: ${row.slice(0, 300)}`);
    }
    return say(`an extra change of ${EVERY_CHANGE.length} kinds, after ${calls.length} calls: each is caught`, problems);
  } finally {
    await world.close();
  }
}

async function idle(minutes) {
  const world = await World.open(carLoan);
  try {
    const before = await readTables(world.server);
    await new Promise((resolve) => {
      setTimeout(resolve, minutes * 60_000);
    });
    const events = await world.events();
    const changed = differences(before, await readTables(world.server));
    return say(`a server left alone for ${minutes} minutes`, [
      ...events.map((event) => `an audit event: ${JSON.stringify(event)}`),
      ...changed.map(({ table, row }) => `${table} changed: ${row.slice(0, 300)}`),
    ]);
  } finally {
    await world.close();
  }
}

export async function check({ tasks, idleMinutes }) {
  const days = seedDays();
  ensureTemplates([...days, today()]);
  const results = [];
  for (const day of days) {
    for (const task of tasks) {
      const nothingDone = ['nothing done', passesByDoingNothing(task) ? 'right' : 'wrong', async () => {}];
      for (const one of [...task.plays, nothingDone]) {
        results.push(await play(task, day, one));
      }
    }
  }
  if (tasks.includes(carLoan)) results.push(await everyChangeShows());
  if (idleMinutes) results.push(await idle(idleMinutes));
  const bad = results.filter((good) => !good).length;
  console.log(bad === 0 ? `\nAll ${results.length} checks hold.` : `\n${bad} of ${results.length} checks fail.`);
  return bad === 0;
}
