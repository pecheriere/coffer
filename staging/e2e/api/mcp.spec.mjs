// The MCP endpoint of the built image, over real HTTP with hand-written JSON-RPC: the protocol,
// who gets in, and that a tool answers what its API operation answers.
import { CheckedApi } from '../support/api.mjs';
import { expect, test } from '../support/fixtures.mjs';
import { CURRENT_REVISION, Mcp, OLDER_REVISION, valueOf } from '../support/mcp.mjs';
import { problemsWith } from '../support/openapi.mjs';

const readTokenOf = async (server) => (await server.signIn('alex')).createToken('read only', 'read');

test('a client connects, lists and calls as the protocol says', async ({ server }) => {
  const mcp = new Mcp(server.base, server.seeded.adminToken);

  const initialized = await mcp.request('initialize', {
    protocolVersion: OLDER_REVISION,
    capabilities: {},
    clientInfo: { name: 'a client', version: '1' },
  });
  expect(initialized.status).toBe(200);
  expect(initialized.headers.get('mcp-session-id')).toBe(null);
  expect(initialized.body.result.protocolVersion).toBe(OLDER_REVISION);
  expect(initialized.body.result.serverInfo.name).toBe('coffer');
  expect(initialized.body.result.capabilities.tools).toBeDefined();

  const noted = await mcp.post({ jsonrpc: '2.0', method: 'notifications/initialized' });
  expect(noted.status).toBe(202);

  const tools = await mcp.tools();
  expect(tools.map(({ name }) => name)).toContain('get_forecast');

  const answer = await mcp.call('whoami');
  expect(answer.isError).toBe(false);
  expect(valueOf(answer).member.username).toBeDefined();
});

test('a client at the current revision needs no handshake', async ({ server }) => {
  const mcp = new Mcp(server.base, server.seeded.adminToken, {
    'MCP-Protocol-Version': CURRENT_REVISION,
    'Mcp-Method': 'tools/call',
    'Mcp-Name': 'whoami',
  });

  const { status, body } = await mcp.request('tools/call', {
    name: 'whoami',
    arguments: {},
    _meta: {
      'io.modelcontextprotocol/protocolVersion': CURRENT_REVISION,
      'io.modelcontextprotocol/clientInfo': { name: 'a client', version: '1' },
      'io.modelcontextprotocol/clientCapabilities': {},
    },
  });

  expect(status).toBe(200);
  expect(valueOf(body.result).agent).toBeDefined();
});

// The problems with a tool's answer against what the OpenAPI document has its operation answer,
// the only place that says what the fields are.
const problemsOf = (method, path, value) =>
  problemsWith(method, `/api/v1${path.split('?')[0]}`, 200, 'application/json', value);

test('each read tool answers what its operation answers, as the document says', async ({
  server,
  api,
}) => {
  const mcp = new Mcp(server.base, server.seeded.adminToken);
  const account = server.seeded.accounts.current;
  const { body: page } = await api.get('/transactions?limit=1');
  const transaction = page.items[0].id;
  const { body: plan } = await api.get('/plan-items');
  const item = plan.items[0].id;
  const month = server.day.slice(0, 7);
  const rates = 'currency=CAD&from=2026-01-01&to=2026-01-31';
  const cases = [
    ['whoami', {}, '/me'],
    ['get_household_settings', {}, '/household/settings'],
    ['list_members', {}, '/members'],
    ['list_accounts', {}, '/accounts'],
    ['get_account', { account_id: account }, `/accounts/${account}`],
    ['list_account_balances', { account_id: account, limit: 5 }, `/accounts/${account}/balances?limit=5`],
    ['list_categories', {}, '/categories'],
    ['list_transactions', { limit: 5 }, '/transactions?limit=5&view=compact'],
    ['list_transactions', { limit: 5, view: 'full' }, '/transactions?limit=5'],
    ['list_review_queue', {}, '/transactions?review=unreviewed&view=compact'],
    ['list_review_queue', { view: 'full' }, '/transactions?review=unreviewed'],
    ['get_transaction', { transaction_id: transaction }, `/transactions/${transaction}`],
    ['list_plan_items', {}, '/plan-items'],
    ['get_plan_item', { item_id: item }, `/plan-items/${item}`],
    ['get_forecast', {}, '/forecast'],
    ['get_plan_vs_actual', { from: month }, `/reports/plan-vs-actual?from=${month}`],
    ['get_net_worth', {}, '/reports/net-worth'],
    ['get_net_worth_change', {}, '/reports/net-worth-change'],
    ['get_fx_coverage', {}, '/fx/coverage'],
    ['list_fx_rates', { currency: 'CAD', from: '2026-01-01', to: '2026-01-31' }, `/fx/rates?${rates}`],
  ];

  for (const [name, args, path] of cases) {
    const rest = await api.get(path);
    expect(rest.status, name).toBe(200);
    const answer = valueOf(await mcp.call(name, args));
    expect(answer, name).toEqual(rest.body);
    expect(problemsOf('GET', path, answer), name).toEqual([]);
  }

  const what = { horizon_months: 3 };
  const rest = await api.post('/forecast/what-if', what);
  const answer = valueOf(await mcp.call('what_if_forecast', what));
  expect(answer).toEqual(rest.body);
  expect(problemsOf('POST', '/forecast/what-if', answer)).toEqual([]);
});

test('a read token is shown no write and is refused one as the API refuses it', async ({
  server,
  api,
}) => {
  const secret = await readTokenOf(server);
  const mcp = new Mcp(server.base, secret);
  const reader = new CheckedApi(server.base, secret);
  const { body: page } = await api.get('/transactions?review=unreviewed&limit=1');
  const { id } = page.items[0];

  const names = (await mcp.tools()).map(({ name }) => name);
  expect(names).toContain('get_forecast');
  expect(names).not.toContain('review_transactions');

  const rest = await reader.post('/transactions/batch', {
    operations: [{ id, patch: { review: 'reviewed' } }],
  });
  expect(rest.status).toBe(403);
  const answer = await mcp.call('review_transactions', {
    operations: [{ id, review: 'reviewed' }],
  });
  expect(answer.isError).toBe(true);
  expect(valueOf(answer)).toEqual(rest.body);

  const { body: seen } = await api.get(`/transactions/${id}`);
  expect(seen.review).toBe('unreviewed');
});

test('a write token reviews, and the answer is the transaction as it now is', async ({
  server,
  api,
}) => {
  const mcp = new Mcp(server.base, server.seeded.adminToken);
  const { body: page } = await api.get('/transactions?review=unreviewed&limit=1');
  const { id } = page.items[0];

  const operations = [{ id, review: 'reviewed' }];
  const short = valueOf(await mcp.call('review_transactions', { operations }));
  const whole = valueOf(await mcp.call('review_transactions', { operations, view: 'full' }));

  const { body: seen } = await api.get(`/transactions/${id}`);
  expect(seen.review).toBe('reviewed');
  // Uncategorized, it is filed nowhere, and the answer leaves that out.
  const filed = seen.splits.map((split) => split.category_name);
  const named = filed.length > 0 ? { filed } : {};
  expect(short.items).toEqual([{ id, revision: seen.revision, ...named }]);
  expect(whole).toEqual({ view: 'full', items: [seen] });
  for (const answer of [short, whole]) {
    expect(problemsOf('POST', '/transactions/batch', answer)).toEqual([]);
  }
});

test('only a good token from no other origin gets in', async ({ server }) => {
  const list = { jsonrpc: '2.0', id: 1, method: 'tools/list' };
  const { adminToken } = server.seeded;

  for (const token of [undefined, 'not-a-token']) {
    const { status, body, headers } = await new Mcp(server.base, token).post(list);
    expect(status).toBe(401);
    expect(body.code).toBe('unauthenticated');
    expect(headers.get('www-authenticate')).toBe('Bearer');
  }

  const foreign = await new Mcp(server.base, adminToken, {
    Origin: 'https://elsewhere.example',
  }).post(list);
  expect(foreign.status).toBe(403);
  expect(foreign.body.code).toBe('cross_origin');

  const own = await new Mcp(server.base, adminToken, { Origin: server.base }).post(list);
  expect(own.status).toBe(200);

  const cookie = await server.signIn('alex');
  const session = await fetch(`${server.base}/mcp`, {
    method: 'POST',
    headers: {
      Cookie: cookie.cookie,
      'Content-Type': 'application/json',
      Accept: 'application/json, text/event-stream',
    },
    body: JSON.stringify(list),
  });
  expect(session.status).toBe(401);

  const opened = await fetch(`${server.base}/mcp`, {
    headers: { Authorization: `Bearer ${adminToken}`, Accept: 'text/event-stream' },
  });
  expect(opened.status).toBe(405);
  expect(opened.headers.get('allow')).toBe('POST');
});

test('nothing of a call reaches the log, at the image\'s own level', async ({ server, api }) => {
  const mcp = new Mcp(server.base, server.seeded.adminToken);
  const { body: page } = await api.get('/transactions?limit=1');

  await mcp.request('initialize', {
    protocolVersion: OLDER_REVISION,
    capabilities: {},
    clientInfo: { name: 'a client that says this of itself', version: '1' },
  });
  await mcp.call('list_transactions', { limit: 1 });

  const logs = await server.logs();
  expect(logs).toContain('coffer is serving');
  expect(logs.includes(page.items[0].description)).toBe(false);
  expect(logs.includes('a client that says this of itself')).toBe(false);
});
