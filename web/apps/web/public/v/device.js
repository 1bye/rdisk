// Tiny 3D kit for drawing drive hardware on a canvas: an orthographic camera with yaw and pitch,
// boxes, flat shapes on planes, and data cells that light up and clear.
window.dev = (() => {
  const gray = (g, a = 1) => {
    g = Math.round(Math.max(0, Math.min(255, g)));
    return `rgba(${g},${g},${Math.max(0, g - 2)},${a})`;
  };

  // World: x right, y toward the viewer, z up. Fits `bounds` into a W x H canvas.
  function projector(yaw, pitch, bounds, W, H, pad = 20) {
    const cy = Math.cos(yaw),
      sy = Math.sin(yaw),
      cp = Math.cos(pitch),
      sp = Math.sin(pitch);
    const [bx0, by0, bz0, bx1, by1, bz1] = bounds;
    const ox = (bx0 + bx1) / 2,
      oy = (by0 + by1) / 2;
    const raw = (x, y, z) => {
      x -= ox;
      y -= oy;
      const xr = x * cy - y * sy,
        yr = x * sy + y * cy;
      return [xr, yr * cp - z * sp, yr * sp + z * cp];
    };
    let minX = Infinity,
      maxX = -Infinity,
      minY = Infinity,
      maxY = -Infinity;
    for (const x of [bx0, bx1])
      for (const y of [by0, by1])
        for (const z of [bz0, bz1]) {
          const [a, b] = raw(x, y, z);
          minX = Math.min(minX, a);
          maxX = Math.max(maxX, a);
          minY = Math.min(minY, b);
          maxY = Math.max(maxY, b);
        }
    const s = Math.min((W - pad * 2) / (maxX - minX), (H - pad) / (maxY - minY));
    const cx = W / 2 - ((minX + maxX) / 2) * s,
      cyy = H / 2 - ((minY + maxY) / 2) * s;
    const P = (x, y, z) => {
      const [a, b, d] = raw(x, y, z);
      return [cx + a * s, cyy + b * s, d];
    };
    const facing = (nx, ny, nz) => (nx * sy + ny * cy) * sp + nz * cp;
    const shade = (nx, ny) => 0.42 + 0.22 * ((nx * cy - ny * sy) * 0.7 + 0.3);
    return { P, s, facing, shade };
  }

  function path(ctx, pts) {
    ctx.beginPath();
    pts.forEach((p, i) => (i ? ctx.lineTo(p[0], p[1]) : ctx.moveTo(p[0], p[1])));
    ctx.closePath();
  }
  function poly(ctx, pts, fill, stroke, lw = 1) {
    path(ctx, pts);
    if (fill) {
      ctx.fillStyle = fill;
      ctx.fill();
    }
    if (stroke) {
      ctx.strokeStyle = stroke;
      ctx.lineWidth = lw;
      ctx.stroke();
    }
  }

  function box(ctx, V, x0, y0, z0, x1, y1, z1, g, { stroke, alpha = 1, wire = false } = {}) {
    const P = V.P;
    const faces = [
      [
        [0, 1, 0],
        [
          [x0, y1, z0],
          [x1, y1, z0],
          [x1, y1, z1],
          [x0, y1, z1],
        ],
      ],
      [
        [0, -1, 0],
        [
          [x1, y0, z0],
          [x0, y0, z0],
          [x0, y0, z1],
          [x1, y0, z1],
        ],
      ],
      [
        [1, 0, 0],
        [
          [x1, y1, z0],
          [x1, y0, z0],
          [x1, y0, z1],
          [x1, y1, z1],
        ],
      ],
      [
        [-1, 0, 0],
        [
          [x0, y0, z0],
          [x0, y1, z0],
          [x0, y1, z1],
          [x0, y0, z1],
        ],
      ],
    ];
    for (const [n, q] of faces) {
      if (V.facing(n[0], n[1], n[2]) <= 0) continue;
      poly(
        ctx,
        q.map((p) => P(...p)),
        wire ? null : gray(g * V.shade(n[0], n[1]), alpha),
        stroke,
      );
    }
    poly(
      ctx,
      [
        [x0, y0, z1],
        [x1, y0, z1],
        [x1, y1, z1],
        [x0, y1, z1],
      ].map((p) => P(...p)),
      wire ? null : gray(g, alpha),
      stroke,
    );
  }

  const arc = (V, cx, cy, r, z, a0, a1, n) =>
    Array.from({ length: n + 1 }, (_, i) => {
      const a = a0 + ((a1 - a0) * i) / n;
      return V.P(cx + r * Math.cos(a), cy + r * Math.sin(a), z);
    });
  const circle = (V, cx, cy, r, z, n = 48) => arc(V, cx, cy, r, z, 0, Math.PI * 2, n);

  // Data cells (or sectors): { kind, lit, alive, tLit, tAlive, at, ord }
  function step(c, now, reduce) {
    if (now < c.at) return;
    c.lit = discKit.ease(c.lit, c.tLit, reduce ? 1 : 0.1);
    c.alive = discKit.ease(c.alive, c.tAlive, reduce ? 1 : 0.08);
  }
  function cellGray(c) {
    if (c.kind === -2) return 24;
    if (c.kind === -1) return 64;
    const on = 100 + 136 * c.lit;
    return 24 + (on - 24) * c.alive;
  }
  function cell(kind, ord) {
    return { kind, ord, lit: 0, alive: 1, tLit: 0, tAlive: 1, at: 0 };
  }

  // A grid of cells on a chip's top face
  function grid(cols, rows, pick, ordOf) {
    const cells = [];
    for (let r = 0; r < rows; r++)
      for (let c = 0; c < cols; c++)
        cells.push(Object.assign(cell(pick(), ordOf(c / cols)), { c, r }));
    return { cols, rows, cells };
  }
  function drawGrid(ctx, V, gr, x0, y0, x1, y1, z, now, reduce) {
    const inset = 0.22,
      cw = (x1 - x0 - inset * 2) / gr.cols,
      ch = (y1 - y0 - inset * 2) / gr.rows,
      gap = 0.14;
    for (const c of gr.cells) {
      step(c, now, reduce);
      const ax = x0 + inset + c.c * cw + (cw * gap) / 2,
        ay = y0 + inset + c.r * ch + (ch * gap) / 2;
      const bx = ax + cw * (1 - gap),
        by = ay + ch * (1 - gap);
      poly(
        ctx,
        [V.P(ax, ay, z), V.P(bx, ay, z), V.P(bx, by, z), V.P(ax, by, z)],
        gray(cellGray(c)),
      );
    }
  }

  function api(items, rnd) {
    const now = () => performance.now();
    return {
      reset() {
        items.forEach((c) => {
          c.tLit = 0;
          c.tAlive = 1;
          c.at = now() + rnd() * 500;
        });
      },
      mark(i) {
        items.forEach((c) => {
          if (c.kind === i) {
            c.tLit = 1;
            c.at = now() + rnd() * 420;
          }
        });
      },
      clear(i) {
        items.forEach((c) => {
          if (c.kind === i) {
            c.tAlive = 0;
            c.at = now() + c.ord * 420 + rnd() * 90;
          }
        });
      },
    };
  }

  return {
    gray,
    projector,
    path,
    poly,
    box,
    arc,
    circle,
    step,
    cellGray,
    cell,
    grid,
    drawGrid,
    api,
  };
})();
