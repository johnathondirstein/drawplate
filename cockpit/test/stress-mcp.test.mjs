/** Broken, oversized and oddly cut input on the MCP server's stdin. */
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const MCP = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', 'mcp.mjs');

/** Sends `chunks` one after another, ends stdin, and gives back every reply and the exit code. */
async function talk(t, chunks) {
  const child = spawn(process.execPath, [MCP], { stdio: ['pipe', 'pipe', 'inherit'] });
  t.after(() => child.kill());
  let out = '';
  child.stdout.setEncoding('utf8').on('data', (chunk) => (out += chunk));
  const closed = new Promise((resolve) => child.on('close', resolve));
  for (const chunk of chunks) {
    await new Promise((resolve) => child.stdin.write(chunk, resolve));
    // Lets the pipe empty, so the pieces arrive as pieces.
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
  child.stdin.end();
  const code = await closed;
  return { code, replies: out.trim().split('\n').filter(Boolean).map((line) => JSON.parse(line)) };
}

const ping = (id) => JSON.stringify({ jsonrpc: '2.0', id, method: 'ping' });
const summary = (replies) => replies.map((r) => r.error?.code ?? r.id);

test('mcp: every broken line gets one error, and the next request is answered', async (t) => {
  const { code, replies } = await talk(t, [
    '{"jsonrpc":"2.0","id":1,"method":\n',
    `${ping(2)}\r\n`,
    '\n  \n\r\n',
    '[1,2]\nnull\n"text"\n',
    'Content-Length: 40\n',
    `${JSON.stringify({ jsonrpc: '2.0', id: 3, method: 'no/such' })}\n`,
    `${JSON.stringify({ jsonrpc: '2.0', method: 'ping' })}\n`,
    Buffer.from([0xff, 0xfe, 0x00, 0x0a]),
    `${ping(4)}\n`,
  ]);
  assert.deepEqual(summary(replies), [-32700, 2, -32600, -32600, -32600, -32700, -32601, -32700, 4]);
  assert.equal(code, 0);
});

test('mcp: a request is read whole however it was cut, and without a last newline', async (t) => {
  // A raw U+2028 is legal inside JSON text and is not the end of a line.
  const name = 'caf\u00e9 \u2028 \u{1f9f5}';
  const call = Buffer.from(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name } }));
  assert.ok(call.includes('\u2028'));
  const bytes = Array.from(call, (_byte, i) => call.subarray(i, i + 1));
  const { code, replies } = await talk(t, [...bytes, `\n${ping(2)}\n${ping(3)}\n{"jsonrpc":"2.0",`, '"id":4,"method":"ping"}']);
  assert.deepEqual(replies.map((r) => r.id).sort(), [1, 2, 3, 4]);
  const answer = replies.find((r) => r.id === 1).result;
  assert.equal(answer.content[0].text, `Unknown tool: ${name}`);
  assert.equal(code, 0);
});

test('mcp: a line over 16 MiB is refused once, skipped to its end, and forgotten', async (t) => {
  const part = Buffer.alloc(4 * 1024 * 1024, 'a');
  const { code, replies } = await talk(t, [`${ping(1)}\n`, part, part, part, part, part, part, `tail\n${ping(2)}\n`]);
  assert.deepEqual(summary(replies), [1, -32600, 2]);
  assert.match(replies[1].error.message, /16 MiB/);
  assert.equal(code, 0);
});
