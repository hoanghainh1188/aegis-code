// Fetches the text of the upstream issues in eval/issues/, which belongs to its authors and is not
// shipped here (eval/README.md, Issue text). Each issue file pins the SHA-256 of the
// text the set was verified with; an issue edited since then is an error, never another input.
// Writes a runnable copy of the set to .workspace/eval/ (ignored by Git).
import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const API = 'https://api.github.com';
const TIMEOUT_MS = 30_000;
const PARALLEL = 8;

const REPO = /^repo = "([A-Za-z0-9-]+\/[A-Za-z0-9_-][A-Za-z0-9_.-]*)"$/m;
const ISSUE = /^issue = ([1-9]\d*)$/m;
const PIN = /^body_sha256 = "([0-9a-f]{64})"$/m;
const BODY = /^body = (".*")$/m;

const sha256 = (text) => createHash('sha256').update(text, 'utf8').digest('hex');

/** Where an issue file says its text is, and the hash that text must have. */
export function readPin(text) {
  const field = (name, pattern) => {
    const value = pattern.exec(text)?.[1];
    if (value === undefined) throw new Error(`no valid ${name}`);
    return value;
  };
  return { repo: field('repo', REPO), issue: Number(field('issue', ISSUE)), hash: field('body_sha256', PIN) };
}

/** The description of an issue as GitHub returns it today; empty when it has none. */
export async function issueText({ repo, issue }, { fetch, token }) {
  const response = await fetch(`${API}/repos/${repo}/issues/${issue}`, {
    headers: {
      Accept: 'application/vnd.github+json',
      'User-Agent': 'eval-fetch',
      ...(token ? { Authorization: `Bearer ${token}` } : {}),
    },
    signal: AbortSignal.timeout(TIMEOUT_MS),
  });
  if (!response.ok) throw new Error(`GitHub answered ${response.status} for ${repo}#${issue}`);
  const { body } = await response.json();
  if (body !== null && typeof body !== 'string') throw new Error(`no issue text in the answer for ${repo}#${issue}`);
  return body ?? '';
}

/** A TOML basic string. JSON escapes the same characters, except DEL. */
const tomlString = (text) => JSON.stringify(text).replaceAll('\u007f', '\\u007f');

const withBody = (text, body) => text.replace(PIN, (line) => `${line}\nbody = ${tomlString(body)}`);

/** The text of an earlier run, or null when there is none or it is not the pinned one. */
function cachedText(path, hash) {
  if (!existsSync(path)) return null;
  const line = BODY.exec(readFileSync(path, 'utf8'))?.[1];
  if (line === undefined) return null;
  try {
    const body = JSON.parse(line);
    return sha256(body) === hash ? body : null;
  } catch {
    return null; // Not written by this script: fetch it again.
  }
}

/** One issue file: its text for the copy, and the problem when that has no body. */
async function complete(name, source, out, options) {
  const text = readFileSync(join(source, 'issues', name), 'utf8');
  try {
    const pin = readPin(text);
    const cached = cachedText(join(out, 'issues', name), pin.hash);
    if (cached !== null) return { name, text: withBody(text, cached) };
    const body = await issueText(pin, options);
    if (sha256(body) !== pin.hash) {
      throw new Error(`${pin.repo}#${pin.issue} changed upstream: its text no longer has the pinned hash`);
    }
    return { name, text: withBody(text, body), fetched: true };
  } catch (error) {
    // The copy keeps the issue without its text: the engine then refuses to run it, and a set
    // never gets smaller without anyone noticing.
    return { name, text, problem: `${name}: ${error.message}` };
  }
}

/** Copies the set in `source` to `out` with the text of every issue whose hash matches. */
export async function fetchIssues({ source, out, token, fetch = globalThis.fetch }) {
  const names = readdirSync(join(source, 'issues'))
    .filter((name) => name.endsWith('.toml'))
    .sort();
  const done = [];
  for (let i = 0; i < names.length; i += PARALLEL) {
    const batch = names.slice(i, i + PARALLEL).map((name) => complete(name, source, out, { fetch, token }));
    done.push(...(await Promise.all(batch)));
  }
  for (const folder of ['issues', 'injection']) rmSync(join(out, folder), { recursive: true, force: true });
  mkdirSync(join(out, 'issues'), { recursive: true });
  for (const { name, text } of done) writeFileSync(join(out, 'issues', name), text);
  // `aegis-local inject` reads the issues from the folder next to its cases.
  cpSync(join(source, 'injection'), join(out, 'injection'), { recursive: true });
  return {
    total: names.length,
    fetched: done.filter((issue) => issue.fetched).length,
    problems: done.flatMap(({ problem }) => problem ?? []),
  };
}

// realpath: import.meta.url is resolved, argv[1] is not (a symlinked checkout, macOS /var).
if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = fileURLToPath(new URL('../..', import.meta.url));
  const { total, fetched, problems } = await fetchIssues({
    source: join(root, 'eval'),
    out: join(root, '.workspace', 'eval'),
    token: process.env.GITHUB_TOKEN || process.env.GH_TOKEN,
  });
  for (const problem of problems) console.error(`FAIL ${problem}`);
  if (problems.length === 0) console.log(`ok   eval issues (${total}, ${fetched} fetched) in .workspace/eval`);
  process.exitCode = problems.length ? 1 : 0;
}
