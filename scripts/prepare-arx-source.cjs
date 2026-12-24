'use strict';
// Build input for Gradle, not an installer. Never edits the submodule or talks to the network.
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const root = path.resolve(__dirname, '..');
const moduleRoot = path.join(root, 'src-tauri', 'android-player');
const vendor = path.join(root, 'vendor', 'arx-player');
const build = path.join(moduleRoot, 'build', 'generated');
const out = path.join(build, 'embeddedArx');
const lock = require(path.join(moduleRoot, 'source.lock.json'));
const git = (cwd, args, extra = {}) => execFileSync('git', args, {
  cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], maxBuffer: 8 * 1024 * 1024, ...extra
});
function prepare() {
  if (!fs.existsSync(path.join(vendor, 'app', 'libs', 'ffmpeg-api.jar'))) {
    throw Error('Missing pinned Android player; run git submodule update --init --recursive');
  }
  if (git(vendor, ['rev-parse', 'HEAD']).trim() !== lock.commit) {
    throw Error('Wrong ARX source revision; run git submodule update --init --recursive');
  }
  const inputPaths = ['app/src/main/java', 'app/src/main/res', 'app/src/main/assets',
    'app/src/main/jniLibs', 'app/src/test/java', 'app/libs', 'doubletapplayerview/src/main/res'];
  const dirty = git(vendor, ['status', '--porcelain', '--untracked-files=normal', '--', ...inputPaths]);
  if (dirty.trim()) throw Error('ARX source differs from the tested revision; commit and repin instead of building undeclared changes.');
  fs.mkdirSync(build, { recursive: true });
  const temp = fs.mkdtempSync(path.join(build, '.embeddedArx-'));
  const assembled = path.join(temp, 'src', 'main');
  try {
    fs.mkdirSync(assembled, { recursive: true });
    const copyTracked = (src, dest) => {
      const prefix = src + '/';
      const entries = git(vendor, ['ls-tree', '-r', '-z', '--name-only', lock.commit, '--', src])
        .split('\0').filter(Boolean);
      if (!entries.length) throw Error('Pinned source input missing: ' + src);
      // Read exact Git blobs, not checkout files: Windows autocrlf must not change a Java diff.
      for (let first = 0; first < entries.length; first += 48) {
        const batch = entries.slice(first, first + 48);
        const packed = git(vendor, ['cat-file', '--batch'], { encoding: null,
          input: batch.map(entry => lock.commit + ':' + entry + '\n').join(''),
          stdio: ['pipe', 'pipe', 'pipe'], maxBuffer: 64 * 1024 * 1024 });
        let at = 0;
        for (const entry of batch) {
          if (!entry.startsWith(prefix)) throw Error('Unexpected input path: ' + entry);
          const newline = packed.indexOf(10, at);
          const header = packed.subarray(at, newline).toString('ascii').match(/^[0-9a-f]{40,64} blob (\d+)$/);
          if (!header || newline < at) throw Error('Missing Git blob: ' + entry);
          const start = newline + 1, end = start + Number(header[1]);
          if (end >= packed.length || packed[end] !== 10) throw Error('Truncated Git blob: ' + entry);
          const to = path.join(assembled, dest, entry.slice(prefix.length));
          fs.mkdirSync(path.dirname(to), { recursive: true });
          fs.writeFileSync(to, packed.subarray(start, end));
          at = end + 1;
        }
      }
    };
    for (const part of ['java', 'res', 'assets']) copyTracked('app/src/main/' + part, part);
    // The existing Lampa library uses the DTPV triangle on collisions and its merged R namespace.
    copyTracked('doubletapplayerview/src/main/res', 'res');
    // Keep host-specific Activity and resource changes outside the pinned repository.
    for (const name of ['lampa-host.patch', 'lampa-resources.patch']) {
      const patchFile = path.join(moduleRoot, 'patches', name);
      const opts = { env: { ...process.env, GIT_CEILING_DIRECTORIES: path.dirname(assembled) } };
      git(assembled, ['-c', 'core.autocrlf=false', 'apply', '--no-index', '--check', '--', patchFile], opts);
      git(assembled, ['-c', 'core.autocrlf=false', 'apply', '--no-index', '--', patchFile], opts);
    }
    const activity = fs.readFileSync(path.join(assembled, 'java', 'com', 'brouken', 'player', 'PlayerActivity.java'), 'utf8');
    const app = fs.readFileSync(path.join(assembled, 'java', 'com', 'brouken', 'player', 'App.java'), 'utf8');
    const style = fs.readFileSync(path.join(assembled, 'res', 'values', 'themes.xml'), 'utf8');
    if (!app.includes('initializeEmbedded(') || !activity.includes('org.lampa.player') ||
        !style.includes('Theme.Player.Lampa')) throw Error('Android host overlay was not applied');
    fs.writeFileSync(path.join(temp, 'SOURCE_COMMIT'), lock.commit + os.EOL);
    fs.rmSync(out, { recursive: true, force: true });
    fs.renameSync(temp, out);
    console.log('Prepared embedded ARX ' + lock.version + ' at ' + lock.commit);
  } finally { fs.rmSync(temp, { recursive: true, force: true }); }
}
try { prepare(); } catch (e) { console.error(e.stderr?.toString()?.trim() || e.message); process.exitCode = 1; }
