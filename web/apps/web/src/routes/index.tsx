import { createFileRoute } from "@tanstack/react-router";
import { useEffect, useState } from "react";

export const Route = createFileRoute("/")({
  component: Home,
});

const INSTALL = "curl -fsSL https://rdisk.1bye.dev/install.sh | sh";

const AGENT_PROMPT = `Free up disk space on this machine with the rdisk CLI (install: ${INSTALL}).
Never delete files yourself: no rm, no hand-picked paths. Only rdisk removes anything.

1. Run \`rdisk plan --mode deep --json > /tmp/rdisk-plan.json\` (read-only; auto-selects safe items and returns a plan_id).
   Run \`rdisk scan > /tmp/rdisk-scan.json\` for the full inventory, including items that are not auto-selected (tier "Rebuild" or "Review").
2. Before touching anything, show me a table: total by category, the 15 largest auto-selected items (size, path, "regenerate" hint), the largest Rebuild and Review items, and any items whose action is "Tool" (these can't be undone).
3. Ask what to clean. Default: auto-selected items only. Never include a Review item unless I name it.
4. For extra items, re-plan with \`rdisk plan --mode deep --select <id> ... --json\` and show the new total.
5. Only after I confirm, run \`rdisk clean --plan <plan_id> --json\`. Plan ids are single-use; if it's refused or says "path changed", start again at step 1.
6. Report what moved to the Trash. Remind me that space is freed when the Trash is emptied, and that \`rdisk undo\` puts everything back.`;

// The disc and terminal are plain scripts from the original design; load them once, in order.
const SCRIPTS = ["/v/canvas.js", "/v/device.js", "/v/hdd3d.js", "/v/app.js"];
let started = false;

function loadScripts() {
  if (started) return;
  started = true;
  SCRIPTS.reduce<Promise<void>>(
    (prev, src) =>
      prev.then(
        () =>
          new Promise((resolve, reject) => {
            const script = document.createElement("script");
            script.src = src;
            script.onload = () => resolve();
            script.onerror = () => reject(new Error(`failed to load ${src}`));
            document.body.appendChild(script);
          }),
      ),
    Promise.resolve(),
  ).catch((error) => console.error(error));
}

function Copy({ text, label }: { text: string; label: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      className="copy"
      onClick={() => {
        void navigator.clipboard.writeText(text).then(() => {
          setCopied(true);
          setTimeout(() => setCopied(false), 1600);
        });
      }}
    >
      {copied ? "copied" : label}
    </button>
  );
}

function Home() {
  useEffect(loadScripts, []);

  return (
    <main>
      <h1 className="name in">rdisk</h1>
      <p className="intro in" style={{ animationDelay: ".08s" }}>
        <em>An open source CLI that frees disk space you won't miss.</em> It finds package caches,
        build output, logs and old agent sessions, shows you a plan, and moves only what you approve
        to the Trash. Changed your mind? <em>rdisk undo</em> puts it all back.
      </p>

      <div className="install in" style={{ animationDelay: ".14s" }}>
        <code>
          <span className="p">$</span> {INSTALL}
        </code>
        <Copy text={INSTALL} label="copy" />
      </div>

      <div className="stage in" style={{ animationDelay: ".18s" }}>
        <div
          className="disc"
          id="disc"
          style={{ height: 330 }}
          aria-label="A drive being cleaned of 38.4 GB of caches and logs"
          role="img"
        />
        <div className="readout">
          <span className="ro-val">
            <span id="val">0.0</span>
            <small>GB</small>
          </span>
          <span className="ro-state" id="state">
            on disk
          </span>
        </div>
        <div className="term-box">
          <div className="term" id="term" aria-label="Example terminal session" />
        </div>
      </div>

      <ul className="cmds in" style={{ animationDelay: ".28s" }}>
        <li>
          <code>rdisk scan</code>
          <span>See what's taking space. Read-only.</span>
        </li>
        <li>
          <code>rdisk plan</code>
          <span>Safe items picked. The rest is your call.</span>
        </li>
        <li>
          <code>rdisk clean</code>
          <span>Move the plan to the Trash.</span>
        </li>
        <li>
          <code>rdisk undo</code>
          <span>Put it all back.</span>
        </li>
      </ul>

      <section className="agent">
        <h2>Hand it to your agent</h2>
        <p>
          Agents can't pass paths to rdisk, only a single-use plan id. Paste this into Claude Code,
          Codex or any coding agent.
        </p>
        <div className="prompt">
          <pre>{AGENT_PROMPT}</pre>
          <Copy text={AGENT_PROMPT} label="copy prompt" />
        </div>
      </section>

      <nav className="links">
        <a href="https://github.com/1bye/rdisk" target="_blank" rel="noopener">
          GitHub
        </a>
        <a href="/install.sh">install.sh</a>
        <span>macOS · MIT / Apache-2.0</span>
      </nav>
    </main>
  );
}
