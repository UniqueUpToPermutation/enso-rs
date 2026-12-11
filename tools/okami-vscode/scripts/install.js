// Install okami-vscode.vsix into a VS Code profile (default: "okami").
//   node scripts/install.js [profile]
// Explains how to create the profile when it doesn't exist yet: the
// `code` CLI can install into a profile, but won't create one.
"use strict";

const { spawnSync } = require("child_process");
const path = require("path");

const profile = process.argv[2] || "okami";
const vsix = path.join(__dirname, "..", "okami-vscode.vsix");
// On Windows `code` is a .cmd script, which needs a shell to run.
const result = spawnSync("code", ["--profile", profile, "--install-extension", vsix, "--force"], {
  encoding: "utf8",
  shell: process.platform === "win32",
});
const output = `${result.stdout || ""}${result.stderr || ""}`;
process.stdout.write(output);

if (result.error) {
  console.error(`\nCouldn't run \`code\` (${result.error.message}).`);
  console.error('Install it on the PATH: Command Palette → "Shell Command: Install \'code\' command in PATH".');
  process.exit(1);
}
if (/profile .* not found/i.test(output)) {
  console.error(`
There's no VS Code profile called "${profile}" yet. Create it once:
  1. Command Palette → "Profiles: New Profile…"
  2. Name: ${profile}
  3. Copy from: Default Profile   (keeps your other extensions)
  4. Create, then "Use for Current Window" (VS Code remembers it for this folder)
Then run this task again, and "Developer: Reload Window".`);
  process.exit(1);
}
if (result.status === 0) {
  console.log(`\nInstalled into the "${profile}" profile. Run "Developer: Reload Window" to load it.`);
}
process.exit(result.status === null ? 1 : result.status);
