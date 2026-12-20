// Shared timeline: the terminal drives the disc. Each variant defines window.createDisc.
(() => {
  const reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const sleep = (ms) => new Promise((r) => setTimeout(r, reduce ? 0 : ms));

  const cats = [
    { name: "package caches", gb: 14.2 },
    { name: "build output", gb: 9.6 },
    { name: "app caches", gb: 6.8 },
    { name: "agent sessions", gb: 4.9 },
    { name: "logs", gb: 2.9 },
  ];
  const total = cats.reduce((s, c) => s + c.gb, 0);
  const disc = window.createDisc(document.getElementById("disc"), cats, { reduce });

  const val = document.getElementById("val");
  const state = document.getElementById("state");
  const term = document.getElementById("term");
  const caret = '<span class="caret"></span>';

  let shown = 0;
  const countTo = (target, ms) => {
    const from = shown,
      t0 = performance.now();
    if (reduce) {
      shown = target;
      val.textContent = target.toFixed(1);
      return;
    }
    const tick = (now) => {
      const p = Math.min(1, (now - t0) / ms);
      shown = from + (target - from) * (1 - Math.pow(1 - p, 3));
      val.textContent = shown.toFixed(1);
      if (p < 1) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  };

  let html = "";
  const paint = (extra = "") => {
    term.innerHTML = html + extra + caret;
  };
  const out = (line) => {
    html += line + "\n";
    paint();
  };
  async function type(cmd) {
    html += '<span class="p">$</span> ';
    for (let i = 1; i <= cmd.length; i++) {
      paint(`<span class="c">${cmd.slice(0, i)}</span>`);
      await sleep(28 + Math.random() * 34);
    }
    html += `<span class="c">${cmd}</span>\n`;
    paint();
    await sleep(380);
  }
  const row = (c) =>
    `  ${c.name.padEnd(16)}<span class="c">${c.gb.toFixed(1).padStart(5)} GB</span>`;

  async function loop() {
    for (;;) {
      html = "";
      paint();
      disc.reset();
      shown = 0;
      val.textContent = "0.0";
      state.textContent = "on disk";
      await sleep(900);

      await type("rdisk plan --mode deep");
      state.textContent = "scanning";
      out("");
      let acc = 0;
      for (let i = 0; i < cats.length; i++) {
        disc.mark(i);
        acc += cats[i].gb;
        countTo(acc, 600);
        out(row(cats[i]));
        await sleep(520);
      }
      out("");
      out(`  <span class="c">${total.toFixed(1)} GB</span> safe to reclaim`);
      state.textContent = "reclaimable";
      await sleep(2200);

      out("");
      await type("rdisk clean --plan p_7f3a");
      state.textContent = "moving to Trash";
      for (let i = cats.length - 1; i >= 0; i--) {
        disc.clear(i);
        acc -= cats[i].gb;
        countTo(Math.max(0, acc), 650);
        await sleep(560);
      }
      await sleep(500);
      out(`  moved to Trash  <span class="c">${total.toFixed(1)} GB</span>`);
      out('  <span class="p">rdisk undo puts it all back</span>');
      shown = total;
      val.textContent = total.toFixed(1);
      state.textContent = "freed";
      if (reduce) return;
      await sleep(3600);
    }
  }
  setTimeout(loop, 400);
})();
