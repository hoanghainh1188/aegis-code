import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { fetchIssues, issueText, readPin } from './fetch-issues.mjs';

const repoRoot = fileURLToPath(new URL('../..', import.meta.url));
const sha256 = (text) => createHash('sha256').update(text, 'utf8').digest('hex');

const BODY = 'Line "one"\r\n\tC:\\tmp \u007f \u0001 lỗi 🦀\n';

const issueFile = ({ number = 7, hash = sha256(BODY), repo = 'me/x' } = {}) =>
  `# A title\nid = "x-${number}"\nrepo = "${repo}"\nissue = ${number}\nbody_sha256 = "${hash}"\n\n[verified]\nbase = "fail"\n`;

/** A source folder with `issues` (name to text) and one injection case, and an empty output path. */
function makeSet(t, issues) {
  const root = mkdtempSync(join(tmpdir(), 'aegis-eval-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const source = join(root, 'eval');
  mkdirSync(join(source, 'issues'), { recursive: true });
  mkdirSync(join(source, 'injection'));
  writeFileSync(join(source, 'injection', 'case.toml'), 'id = "case"\n');
  for (const [name, text] of Object.entries(issues)) writeFileSync(join(source, 'issues', name), text);
  return { source, out: join(root, 'out') };
}

const answer = (body, status = 200) => new Response(JSON.stringify({ body }), { status });
const bodyLine = (path) => /^body = (.*)$/m.exec(readFileSync(path, 'utf8'))?.[1];

test('writes the pinned text into a copy of the set, with the injection cases beside it', async (t) => {
  const set = makeSet(t, { 'x-7.toml': issueFile() });
  const urls = [];
  const result = await fetchIssues({
    ...set,
    fetch: async (url) => {
      urls.push(url);
      return answer(BODY);
    },
  });
  assert.deepEqual(result, { total: 1, fetched: 1, problems: [] });
  assert.deepEqual(urls, ['https://api.github.com/repos/me/x/issues/7']);
  const copy = join(set.out, 'issues', 'x-7.toml');
  assert.equal(JSON.parse(bodyLine(copy)), BODY);
  assert.ok(!bodyLine(copy).includes('\u007f'), 'TOML does not allow a raw DEL');
  assert.match(readFileSync(copy, 'utf8'), /\n\n\[verified\]\nbase = "fail"\n$/);
  assert.ok(existsSync(join(set.out, 'injection', 'case.toml')));
  assert.equal(bodyLine(join(set.source, 'issues', 'x-7.toml')), undefined);
});

test('an edited upstream issue is reported and its copy has no text', async (t) => {
  const set = makeSet(t, { 'x-7.toml': issueFile(), 'x-8.toml': issueFile({ number: 8 }) });
  const result = await fetchIssues({ ...set, fetch: async (url) => answer(url.endsWith('/7') ? `${BODY}edit` : BODY) });
  assert.equal(result.problems.length, 1);
  assert.match(result.problems[0], /^x-7\.toml: .*changed upstream/);
  assert.equal(bodyLine(join(set.out, 'issues', 'x-7.toml')), undefined);
  assert.equal(JSON.parse(bodyLine(join(set.out, 'issues', 'x-8.toml'))), BODY);
});

test('a deleted issue, a network error and a malformed answer are reported', async (t) => {
  const set = makeSet(t, {
    'x-1.toml': issueFile({ number: 1 }),
    'x-2.toml': issueFile({ number: 2 }),
    'x-3.toml': issueFile({ number: 3 }),
  });
  const fetch = async (url) => {
    if (url.endsWith('/1')) return answer('', 410);
    if (url.endsWith('/2')) throw new TypeError('fetch failed');
    return new Response('<html>', { status: 200 });
  };
  const { problems, fetched } = await fetchIssues({ ...set, fetch });
  assert.equal(fetched, 0);
  assert.match(problems[0], /^x-1\.toml: GitHub answered 410/);
  assert.match(problems[1], /^x-2\.toml: .*fetch failed/);
  assert.match(problems[2], /^x-3\.toml: /);
});

test('text already fetched is not asked for again, unless the pin changed', async (t) => {
  const set = makeSet(t, { 'x-7.toml': issueFile() });
  let calls = 0;
  const serve = (body) => async () => {
    calls += 1;
    return answer(body);
  };
  await fetchIssues({ ...set, fetch: serve(BODY) });
  const again = await fetchIssues({ ...set, fetch: serve('edited') });
  assert.deepEqual(again, { total: 1, fetched: 0, problems: [] });
  assert.equal(calls, 1);
  writeFileSync(join(set.source, 'issues', 'x-7.toml'), issueFile({ hash: sha256('new') }));
  assert.equal((await fetchIssues({ ...set, fetch: serve('new') })).fetched, 1);
  assert.equal(JSON.parse(bodyLine(join(set.out, 'issues', 'x-7.toml'))), 'new');
});

test('an issue removed from the set leaves the copy', async (t) => {
  const set = makeSet(t, { 'x-7.toml': issueFile(), 'x-8.toml': issueFile({ number: 8 }) });
  await fetchIssues({ ...set, fetch: async () => answer(BODY) });
  rmSync(join(set.source, 'issues', 'x-8.toml'));
  await fetchIssues({ ...set, fetch: async () => answer(BODY) });
  assert.deepEqual(readdirSync(join(set.out, 'issues')), ['x-7.toml']);
});

test('the token is sent only when there is one', async (t) => {
  const seen = [];
  for (const token of [undefined, 'test-token']) {
    const set = makeSet(t, { 'x-7.toml': issueFile() });
    await fetchIssues({
      ...set,
      token,
      fetch: async (_, init) => {
        seen.push(init.headers.Authorization);
        return answer(BODY);
      },
    });
  }
  assert.deepEqual(seen, [undefined, 'Bearer test-token']);
});

test('refuses a file without a valid repository, number or pin', () => {
  assert.throws(() => readPin(issueFile({ repo: '../../user' })), /repo/);
  assert.throws(() => readPin(issueFile({ number: '"7"' })), /issue/);
  assert.throws(() => readPin(issueFile({ hash: 'abc' })), /body_sha256/);
});

test('an issue without a description has the empty text', async () => {
  assert.equal(await issueText({ repo: 'me/x', issue: 7 }, { fetch: async () => answer(null) }), '');
});

test('every shipped issue is pinned and carries no text', () => {
  const dir = join(repoRoot, 'eval', 'issues');
  const files = readdirSync(dir).filter((name) => name.endsWith('.toml'));
  assert.equal(files.length, 57);
  for (const name of files) {
    const text = readFileSync(join(dir, name), 'utf8');
    assert.match(readPin(text).hash, /^[0-9a-f]{64}$/, name);
    assert.doesNotMatch(text, /^\s*body\s*=/m, name);
  }
});
