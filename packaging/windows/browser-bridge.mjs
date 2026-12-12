#!/usr/bin/env node
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { chromium } from "playwright-core";

const CDP_PORT = Number(process.env.PAO_CDP_PORT || 9222);
const CDP_URL = process.env.PAO_CDP_URL || `http://127.0.0.1:${CDP_PORT}`;

const out = (v) => console.log("@@OUT " + JSON.stringify(v));

function paoHome() {
  if (process.env.PAO_HOME) return process.env.PAO_HOME;
  return path.join(process.env.HOME || process.env.USERPROFILE || os.homedir(), ".pao");
}

function findBrowserExecutable() {
  if (process.env.PAO_CHROME_PATH && fs.existsSync(process.env.PAO_CHROME_PATH)) {
    return process.env.PAO_CHROME_PATH;
  }
  const pf = process.env["ProgramFiles"] || "C:\\Program Files";
  const pf86 = process.env["ProgramFiles(x86)"] || "C:\\Program Files (x86)";
  const local = process.env["LOCALAPPDATA"] || path.join(os.homedir(), "AppData", "Local");
  const candidates =
    process.platform === "win32"
      ? [
          path.join(pf, "Google", "Chrome", "Application", "chrome.exe"),
          path.join(pf86, "Google", "Chrome", "Application", "chrome.exe"),
          path.join(local, "Google", "Chrome", "Application", "chrome.exe"),
          path.join(pf, "Microsoft", "Edge", "Application", "msedge.exe"),
          path.join(pf86, "Microsoft", "Edge", "Application", "msedge.exe"),
          path.join(local, "Microsoft", "Edge", "Application", "msedge.exe"),
        ]
      : [
          "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
          "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
          "/usr/bin/google-chrome",
          "/usr/bin/chromium",
        ];
  return candidates.find((p) => fs.existsSync(p)) || null;
}

async function isCdpReady() {
  try {
    const res = await fetch(`${CDP_URL}/json/version`, { signal: AbortSignal.timeout(1000) });
    return res.ok;
  } catch {
    return false;
  }
}

async function ensureBrowserRunning() {
  if (await isCdpReady()) return;
  const exe = findBrowserExecutable();
  if (!exe) throw new Error("Chrome or Edge not found. Install Chrome/Edge or set PAO_CHROME_PATH.");
  const profileDir = path.join(paoHome(), "browser-profile");
  fs.mkdirSync(profileDir, { recursive: true });
  const child = spawn(
    exe,
    [
      `--remote-debugging-port=${CDP_PORT}`,
      `--user-data-dir=${profileDir}`,
      "--no-first-run",
      "--no-default-browser-check",
      "about:blank",
    ],
    { detached: true, stdio: "ignore", windowsHide: false },
  );
  child.unref();
  const deadline = Date.now() + 15000;
  while (Date.now() < deadline) {
    if (await isCdpReady()) return;
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error(`Timed out waiting for browser CDP at ${CDP_URL}`);
}

async function getActivePage(browser) {
  let ctx = browser.contexts()[0] || (await browser.newContext({ viewport: null }));
  const pages = ctx.pages().filter((p) => !p.isClosed());
  return pages.length ? pages[pages.length - 1] : await ctx.newPage();
}

async function resolveLocator(page, target) {
  const selector = /^@\d+$/.test(target) ? `[data-pao-ref="${target}"]` : target;
  for (const frame of page.frames()) {
    try {
      const loc = frame.locator(selector).first();
      if ((await loc.count()) > 0) return loc;
    } catch {}
  }
  return page.locator(selector).first();
}

async function takeSnapshot(page, fullPage) {
  const url = page.url();
  const title = await page.title().catch(() => "");
  const items = [];
  let nextRef = 1;
  for (const frame of page.frames()) {
    try {
      const res = await frame.evaluate(
        ({ startRef, includeFull }) => {
          const sel = "a[href],button,input,textarea,select,[role='button'],[role='link'],[role='textbox'],[role='tab'],[role='menuitem'],[contenteditable='true']";
          const list = [];
          let ref = startRef;
          for (const el of document.querySelectorAll(sel)) {
            const rect = el.getBoundingClientRect();
            if (rect.width <= 0 || rect.height <= 0) continue;
            if (!includeFull && (rect.bottom < 0 || rect.top > window.innerHeight * 1.5)) continue;
            const id = `@${ref++}`;
            el.setAttribute("data-pao-ref", id);
            const tag = el.tagName.toLowerCase();
            const role = el.getAttribute("role") || "";
            const type = el.getAttribute("type") || "";
            const label = (
              el.getAttribute("aria-label") ||
              el.getAttribute("placeholder") ||
              el.getAttribute("title") ||
              el.innerText ||
              el.value ||
              ""
            ).replace(/\s+/g, " ").trim().slice(0, 80);
            list.push(`${id} <${tag}${type ? `:${type}` : ""}${role ? ` role=${role}` : ""}> ${label}`);
            if (list.length >= 160) break;
          }
          const bodyText = (document.body?.innerText || "").replace(/\s+/g, " ").trim().slice(0, includeFull ? 6000 : 2500);
          return { nextRef: ref, list, bodyText };
        },
        { startRef: nextRef, includeFull: Boolean(fullPage) },
      );
      nextRef = res.nextRef;
      if (res.list.length) items.push(...res.list);
      if (frame === page.mainFrame() && res.bodyText) items.unshift(`TEXT: ${res.bodyText}`);
    } catch {}
  }
  return `URL: ${url}\nTITLE: ${title}\n${items.join("\n")}`;
}

async function runAction(page, action) {
  switch (action.type) {
    case "goto":
      await page.goto(action.url, { waitUntil: "domcontentloaded", timeout: 45000 });
      return { url: page.url(), title: await page.title().catch(() => "") };
    case "snapshot":
      return await takeSnapshot(page, action.full_page);
    case "click":
      await (await resolveLocator(page, action.target)).click({ timeout: 15000 });
      await page.waitForLoadState("domcontentloaded", { timeout: 5000 }).catch(() => {});
      return await takeSnapshot(page, false);
    case "fill":
      await (await resolveLocator(page, action.target)).fill(action.text, { timeout: 15000 });
      return "filled";
    case "paste_text": {
      if (action.target) {
        await (await resolveLocator(page, action.target)).click({ timeout: 15000 });
        await new Promise((r) => setTimeout(r, 120));
      }
      const handled = await page.evaluate((payload) => {
        let el = document.activeElement;
        while (el && el.tagName === "IFRAME") {
          try {
            const inner = el.contentDocument && el.contentDocument.activeElement;
            if (!inner || inner === el) break;
            el = inner;
          } catch { break; }
        }
        if (!el) return false;
        try {
          const dt = new DataTransfer();
          dt.setData("text/plain", payload);
          const ev = new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true });
          el.dispatchEvent(ev);
          return ev.defaultPrevented;
        } catch { return false; }
      }, action.text).catch(() => false);
      if (!handled) {
        const lines = String(action.text).split(/\r?\n/);
        for (let i = 0; i < lines.length; i++) {
          if (lines[i].length > 0) await page.keyboard.insertText(lines[i]);
          if (i + 1 < lines.length) await page.keyboard.press("Enter");
        }
      }
      await new Promise((r) => setTimeout(r, 250));
      return { method: handled ? "paste_event" : "insert_text", chars: String(action.text).length, snapshot: await takeSnapshot(page, false) };
    }
    case "press":
      await page.keyboard.press(action.key);
      await page.waitForLoadState("domcontentloaded", { timeout: 3000 }).catch(() => {});
      return await takeSnapshot(page, false);
    case "screenshot":
      fs.mkdirSync(path.dirname(action.path), { recursive: true });
      await page.screenshot({ path: action.path });
      return action.path;
    case "upload_files": {
      const mode = action.mode || "auto";
      const loc = await resolveLocator(page, action.target);
      const viaChooser = async () => {
        const [chooser] = await Promise.all([page.waitForEvent("filechooser", { timeout: 10000 }), loc.click({ timeout: 15000 })]);
        await chooser.setFiles(action.paths);
      };
      if (mode === "input") await loc.setInputFiles(action.paths);
      else if (mode === "chooser") await viaChooser();
      else { try { await loc.setInputFiles(action.paths); } catch { await viaChooser(); } }
      await new Promise((r) => setTimeout(r, 800));
      return { uploaded: action.paths, dialog: null, snapshot: await takeSnapshot(page, false) };
    }
    case "download": {
      const timeoutMs = Math.max(5, Math.min(300, Number(action.timeout_secs || 30))) * 1000;
      const loc = await resolveLocator(page, action.target);
      const [download] = await Promise.all([page.waitForEvent("download", { timeout: timeoutMs }), loc.click({ timeout: 15000 })]);
      fs.mkdirSync(path.dirname(action.output_path), { recursive: true });
      await download.saveAs(action.output_path);
      return { saved_path: action.output_path, suggested_filename: download.suggestedFilename(), url: download.url() };
    }
    case "fill_secret": {
      const origin = await page.evaluate(() => location.origin);
      if (!Array.isArray(action.origins) || !action.origins.includes(origin)) return { error: `origin mismatch: page is ${origin}` };
      await (await resolveLocator(page, action.target)).fill(action.secret, { timeout: 15000 });
      return "filled";
    }
    case "dialog_message":
      return null;
    case "dialog": {
      const cdp = await page.context().newCDPSession(page);
      try {
        await cdp.send("Page.handleJavaScriptDialog", { accept: Boolean(action.accept) });
        return action.accept ? "dialog accepted" : "dialog dismissed";
      } catch { return "no dialog is open"; } finally { await cdp.detach().catch(() => {}); }
    }
    case "handoff":
      await page.bringToFront().catch(() => {});
      return "handed off";
    case "resume":
      return { url: page.url(), title: await page.title().catch(() => "") };
    case "finish":
      await page.close().catch(() => {});
      return "finished";
    default:
      return { error: `unsupported action: ${action.type}` };
  }
}

async function main() {
  const chunks = [];
  for await (const c of process.stdin) chunks.push(c);
  const { action } = JSON.parse(Buffer.concat(chunks).toString("utf8").trim());
  await ensureBrowserRunning();
  const browser = await chromium.connectOverCDP(CDP_URL);
  console.log("@@SPACE 1");
  try {
    const page = await getActivePage(browser);
    out(await runAction(page, action));
  } finally {
    await browser.close().catch(() => {});
  }
  process.exit(0);
}

main().catch((err) => {
  out({ error: err?.message || String(err) });
  process.exit(1);
});
