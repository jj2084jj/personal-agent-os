// Checks the agent skills under .claude/skills (or each --dir folder): front matter, the naming rule, description length, local links, and
// that a shared skill does not name this project (project values live in project.config.json).
// Usage: node tools/kb/skills.mjs [repoRoot] [--dir <folder> ...] [--skill <name> ...]   exit 1 on any problem.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  PROJECT_CONFIG,
  PROJECT_NAME_MIN_CHECK,
  SKILL_DESCRIPTION_MAX,
  SKILL_FILE,
  SKILL_NAME_FORBIDDEN,
  SKILL_NAME_MAX,
  SKILL_NAME_PATTERN,
  SKILLS_DIR,
} from './kb.constants.mjs';
import { readIfExists } from './kb.utils.mjs';

const args = process.argv.slice(2);
const dirArgs = args.flatMap((arg, index) => (args[index - 1] === '--dir' ? [arg] : []));
const skillArgs = args.flatMap((arg, index) => (args[index - 1] === '--skill' ? [arg] : []));
const rootArg = args.find((arg, index) => !arg.startsWith('--') && args[index - 1] !== '--dir' && args[index - 1] !== '--skill');
const skillDirs = dirArgs.length > 0 ? dirArgs : [SKILLS_DIR];
const skillFilter = skillArgs.length > 0 ? new Set(skillArgs) : null;
const repoRoot = path.resolve(rootArg ?? path.join(path.dirname(fileURLToPath(import.meta.url)), '..', '..'));

function frontMatter(text) {
  const match = text.match(/^---\r?\n([\s\S]*?)\r?\n---\r?\n/);
  if (!match) return null;
  const fields = {};
  for (const line of match[1].split(/\r?\n/)) {
    const field = line.match(/^([A-Za-z_-]+):\s*(.*)$/);
    if (field) fields[field[1]] = field[2].trim();
  }
  return fields;
}

function localLinks(text) {
  return [...text.matchAll(/\]\(([^)\s]+)\)/g)]
    .map((match) => match[1])
    .filter((target) => !/^[a-z][a-z0-9+.-]*:/i.test(target) && !target.startsWith('#'))
    .map((target) => target.split('#')[0]);
}

function projectName() {
  try {
    const name = JSON.parse(readIfExists(path.join(repoRoot, PROJECT_CONFIG)) ?? '{}').name;
    return typeof name === 'string' && name.trim().length >= PROJECT_NAME_MIN_CHECK ? name.trim() : null;
  } catch {
    return null;
  }
}

function checkSkill(skillsDir, folder, problems) {
  const dir = path.join(repoRoot, skillsDir, folder);
  const text = readIfExists(path.join(dir, SKILL_FILE));
  if (text === null) return problems.push(`${folder}: no ${SKILL_FILE}`);
  const fields = frontMatter(text);
  if (!fields) return problems.push(`${folder}: ${SKILL_FILE} has no front matter (--- name, description ---)`);
  const { name, description } = fields;
  if (!name) problems.push(`${folder}: name is missing`);
  else {
    if (name !== folder) problems.push(`${folder}: name "${name}" differs from its folder`);
    if (!SKILL_NAME_PATTERN.test(name)) problems.push(`${folder}: name "${name}" must be lower-case words joined by hyphens`);
    if (name.length > SKILL_NAME_MAX) problems.push(`${folder}: name is ${name.length} characters (at most ${SKILL_NAME_MAX})`);
    for (const word of SKILL_NAME_FORBIDDEN) {
      if (name.toLowerCase().includes(word)) problems.push(`${folder}: name "${name}" must not contain "${word}"`);
    }
  }
  if (!description) problems.push(`${folder}: description is missing`);
  else if (/^[>|][+-]?\d*$/.test(description)) {
    problems.push(`${folder}: description must be written on one line (a "${description}" block cannot be length-checked)`);
  } else if ([...description].length > SKILL_DESCRIPTION_MAX) {
    problems.push(`${folder}: description is ${[...description].length} characters (at most ${SKILL_DESCRIPTION_MAX})`);
  }
  for (const target of localLinks(text)) {
    if (target && !fs.existsSync(path.join(dir, target))) problems.push(`${folder}: link ${target} points to nothing`);
  }
  const own = projectName();
  if (own && text.includes(own)) problems.push(`${folder}: names this project ("${own}"); keep project values in ${PROJECT_CONFIG}`);
  return undefined;
}

function skillFolders(skillsDir) {
  const skillsRoot = path.join(repoRoot, skillsDir);
  if (!fs.existsSync(skillsRoot)) return [];
  return fs.readdirSync(skillsRoot, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => entry.name).sort();
}

const problems = [];
let count = 0;
for (const skillsDir of skillDirs) {
  for (const folder of skillFolders(skillsDir)) {
    if (skillFilter && !skillFilter.has(folder)) continue;
    count += 1;
    checkSkill(skillsDir, folder, problems);
  }
}
console.log(`skills ${count}`);
for (const problem of problems) console.error(`error skill ${problem}`);
console.log(problems.length === 0 ? 'ok' : `failed: ${problems.length} problem(s)`);
process.exit(problems.length === 0 ? 0 : 1);
