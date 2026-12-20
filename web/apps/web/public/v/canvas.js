// Small helpers shared by the disc variants.
window.discKit = {
  canvas(host) {
    const cv = document.createElement("canvas");
    host.appendChild(cv);
    const ctx = cv.getContext("2d");
    const box = { W: 0, H: 0 };
    const size = () => {
      const r = host.getBoundingClientRect();
      const dpr = window.devicePixelRatio || 1;
      box.W = r.width;
      box.H = r.height;
      cv.width = Math.round(r.width * dpr);
      cv.height = Math.round(r.height * dpr);
      cv.style.width = r.width + "px";
      cv.style.height = r.height + "px";
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    };
    size();
    addEventListener("resize", size);
    return { cv, ctx, box };
  },
  // Seeded random so every load draws the same disc.
  rng(seed = 7) {
    return () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  },
  // Pick sector kinds in runs, so data looks clustered like a real drive.
  // Returns -2 free, -1 system data, or a category index.
  picker(cats, rnd, stick = 0.68) {
    const sum = cats.reduce((s, c) => s + c.gb, 0);
    const weights = [
      { k: -2, w: 0.16 },
      { k: -1, w: 0.42 },
      ...cats.map((c, i) => ({ k: i, w: (0.42 * c.gb) / sum })),
    ];
    let prev = -1;
    return () => {
      if (rnd() < stick) return prev;
      let x = rnd();
      for (const { k, w } of weights) {
        if ((x -= w) <= 0) return (prev = k);
      }
      return (prev = -1);
    };
  },
  ease: (cur, target, k) => cur + (target - cur) * k,
};
