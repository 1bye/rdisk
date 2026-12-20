// An open 3.5" hard drive, drawn in detail: machined case with a shaped cavity, a two-platter
// stack with a reflective surface and clamp, the actuator (pivot, arm, flexure, slider, voice
// coil under its magnet), flex cable, parking ramp, filter, connectors and screws.
// Planned sectors light up while the head seeks; cleaned sectors go dark and the head parks.
window.createDisc = (host, cats, { reduce }) => {
  const { ctx, box } = discKit.canvas(host);
  const rnd = discKit.rng(41);
  const pick = discKit.picker(cats, rnd);
  const { gray, poly, path } = dev;
  const TAU = Math.PI * 2;

  // Geometry, in drive units (roughly 1 unit = 1 cm)
  const L = 14.6,
    WD = 10.2,
    H = 2.6,
    DEPTH = 1.25;
  const fz = H - DEPTH; // cavity floor
  const C = [5.35, 5.1],
    PR = 4.35,
    RP = 4.65; // platter centre, platter radius, pocket radius
  const RECT = { x0: 7.4, y0: 0.55, x1: L - 0.55, y1: WD - 0.55, r: 1.2 };
  const pz = fz + 0.6; // top platter surface
  const az = pz + 0.28; // arm height
  const RINGS = 12,
    R0 = 0.3,
    R1 = 0.95;
  const PIV = [11.9, 7.0],
    ARM = 6.4;
  const toC = Math.atan2(C[1] - PIV[1], C[0] - PIV[0]);
  const dC = Math.hypot(C[0] - PIV[0], C[1] - PIV[1]);
  const PARK = PR + 0.95;
  const armAngle = (rr) =>
    toC + Math.acos(Math.max(-1, Math.min(1, (dC * dC + ARM * ARM - rr * rr) / (2 * dC * ARM))));

  // Cavity outline: the platter pocket joined to the actuator pocket
  const inRect = (x, y) => x > RECT.x0 && x < RECT.x1 && y > RECT.y0 && y < RECT.y1;
  const inPocket = (x, y) => Math.hypot(x - C[0], y - C[1]) < RP;
  const circlePts = Array.from({ length: 96 }, (_, i) => {
    const a = (i / 96) * TAU;
    return [C[0] + RP * Math.cos(a), C[1] + RP * Math.sin(a)];
  });
  const rectPts = (() => {
    const { x0, y0, x1, y1, r } = RECT,
      pts = [];
    const corner = (cx, cy, a0) => {
      for (let i = 0; i <= 8; i++) {
        const a = a0 + (i / 8) * (Math.PI / 2);
        pts.push([cx + r * Math.cos(a), cy + r * Math.sin(a)]);
      }
    };
    corner(x1 - r, y0 + r, -Math.PI / 2);
    corner(x1 - r, y1 - r, 0);
    corner(x0 + r, y1 - r, Math.PI / 2);
    corner(x0 + r, y0 + r, Math.PI);
    return pts;
  })();
  const walls = [];
  const addWalls = (pts, outside, inside) => {
    for (let i = 0; i < pts.length; i++) {
      const a = pts[i],
        b = pts[(i + 1) % pts.length];
      const mx = (a[0] + b[0]) / 2,
        my = (a[1] + b[1]) / 2;
      if (outside(mx, my)) continue;
      let nx = -(b[1] - a[1]),
        ny = b[0] - a[0];
      const len = Math.hypot(nx, ny);
      nx /= len;
      ny /= len;
      if (!inside(mx + nx * 0.05, my + ny * 0.05)) {
        nx = -nx;
        ny = -ny;
      }
      walls.push({ a, b, nx, ny });
    }
  };
  addWalls(circlePts, inRect, inPocket);
  addWalls(rectPts, inPocket, inRect);

  // Data on the top platter
  const sectors = [];
  for (let k = 0; k < RINGS; k++) {
    const n = 18 + k * 4;
    for (let j = 0; j < n; j++) {
      sectors.push(
        Object.assign(dev.cell(pick(), j / n), {
          ring: k,
          a0: (j / n) * TAU,
          a1: ((j + 1) / n) * TAU,
        }),
      );
    }
  }

  let headR = PARK,
    headT = PARK,
    busy = false,
    rot = 0,
    t = 0,
    last = performance.now();

  function frame(now) {
    const dt = Math.min(50, now - last);
    last = now;
    t += dt;
    if (!reduce) rot += dt * 0.0007;
    const { W, H: CH } = box;
    ctx.clearRect(0, 0, W, CH);
    const yaw = -0.42 + (reduce ? 0 : Math.sin(t * 0.0004) * 0.06);
    const V = dev.projector(yaw, 0.92, [0, 0, 0, L, WD, H + 0.3], W, CH, 16);
    const P = V.P;
    const at3 = (pts, z) => pts.map(([x, y]) => P(x, y, z));
    const circ = (cx, cy, r, z, n = 32) => dev.circle(V, cx, cy, r, z, n);
    const extrude = (xy, z0, z1, side, top, stroke) => {
      const steps = Math.max(2, Math.ceil((z1 - z0) / 0.08));
      for (let i = 0; i < steps; i++) poly(ctx, at3(xy, z0 + ((z1 - z0) * i) / steps), side);
      poly(ctx, at3(xy, z1), top, stroke);
    };
    const ringXY = (cx, cy, r, n = 24) =>
      Array.from({ length: n }, (_, i) => [
        cx + r * Math.cos((i / n) * TAU),
        cy + r * Math.sin((i / n) * TAU),
      ]);
    const line = (a, b, stroke, lw = 1) => {
      ctx.beginPath();
      ctx.moveTo(a[0], a[1]);
      ctx.lineTo(b[0], b[1]);
      ctx.strokeStyle = stroke;
      ctx.lineWidth = lw;
      ctx.stroke();
    };

    // Soft shadow
    ctx.save();
    ctx.shadowColor = "rgba(0,0,0,0.85)";
    ctx.shadowBlur = 28;
    ctx.shadowOffsetY = 14;
    poly(
      ctx,
      at3(
        [
          [0, 0],
          [L, 0],
          [L, WD],
          [0, WD],
        ],
        0,
      ),
      "#0a0a0a",
    );
    ctx.restore();

    // Case body
    dev.box(ctx, V, 0, 0, 0, L, WD, H, 50);
    // Circuit board sandwiched underneath, and side details
    if (V.facing(0, 1, 0) > 0) {
      poly(ctx, [P(0, WD, 0), P(L, WD, 0), P(L, WD, 0.28), P(0, WD, 0.28)], gray(16));
      for (const x of [2.6, 7.3, 12.0]) {
        poly(
          ctx,
          Array.from({ length: 16 }, (_, i) => {
            const a = (i / 16) * TAU;
            return P(x + 0.2 * Math.cos(a), WD + 0.002, 1.05 + 0.2 * Math.sin(a));
          }),
          gray(10),
          gray(70, 0.5),
        );
      }
    }
    if (V.facing(-1, 0, 0) > 0) {
      poly(ctx, [P(0, 0, 0), P(0, WD, 0), P(0, WD, 0.28), P(0, 0, 0.28)], gray(14));
      const slot = (y0, y1) => {
        poly(
          ctx,
          [P(-0.002, y0, 0.55), P(-0.002, y1, 0.55), P(-0.002, y1, 1.45), P(-0.002, y0, 1.45)],
          gray(9),
          gray(60, 0.4),
        );
        poly(
          ctx,
          [
            P(-0.004, y0 + 0.2, 0.85),
            P(-0.004, y1 - 0.2, 0.85),
            P(-0.004, y1 - 0.2, 1.05),
            P(-0.004, y0 + 0.2, 1.05),
          ],
          gray(48),
        );
      };
      slot(1.3, 3.5);
      slot(3.9, 7.4);
      for (let r = 0; r < 2; r++)
        for (let c = 0; c < 4; c++) {
          const p = P(-0.004, 7.95 + c * 0.3, 0.8 + r * 0.35);
          ctx.fillStyle = gray(130);
          ctx.fillRect(p[0] - 1, p[1] - 1, 2, 2);
        }
    }
    // Machined top with a soft sheen
    const topPts = at3(
      [
        [0, 0],
        [L, 0],
        [L, WD],
        [0, WD],
      ],
      H,
    );
    const tg = ctx.createLinearGradient(topPts[0][0], topPts[0][1], topPts[2][0], topPts[2][1]);
    tg.addColorStop(0, gray(56));
    tg.addColorStop(0.45, gray(76));
    tg.addColorStop(1, gray(48));
    poly(ctx, topPts, tg);
    line(P(0, WD, H), P(L, WD, H), "rgba(255,255,255,0.16)");
    line(P(0, 0, H), P(0, WD, H), "rgba(255,255,255,0.12)");
    poly(
      ctx,
      at3(
        [
          [0.16, 0.16],
          [L - 0.16, 0.16],
          [L - 0.16, WD - 0.16],
          [0.16, WD - 0.16],
        ],
        H + 0.001,
      ),
      null,
      "rgba(0,0,0,0.28)",
    );

    // ---- Inside the cavity, clipped to its opening ----
    ctx.save();
    ctx.beginPath();
    for (const shape of [circlePts, rectPts]) {
      at3(shape, H).forEach((p, i) => (i ? ctx.lineTo(p[0], p[1]) : ctx.moveTo(p[0], p[1])));
      ctx.closePath();
    }
    ctx.clip("nonzero");

    // Floor and walls
    const fl = at3(
      [
        [0, 0],
        [L, 0],
        [L, WD],
        [0, WD],
      ],
      fz,
    );
    const fg = ctx.createLinearGradient(fl[0][0], fl[0][1], fl[2][0], fl[2][1]);
    fg.addColorStop(0, gray(11));
    fg.addColorStop(1, gray(19));
    poly(ctx, fl, fg);
    for (const w of walls) {
      if (V.facing(w.nx, w.ny, 0) <= 0) continue;
      poly(
        ctx,
        [P(w.a[0], w.a[1], fz), P(w.b[0], w.b[1], fz), P(w.b[0], w.b[1], H), P(w.a[0], w.a[1], H)],
        gray(22 + 36 * V.shade(w.nx, w.ny)),
        gray(22 + 36 * V.shade(w.nx, w.ny)),
        0.6,
      );
    }

    // Recirculation filter
    dev.box(ctx, V, 8.1, 8.45, fz, 9.6, 9.35, fz + 0.55, 30);
    for (let i = 1; i < 6; i++)
      line(P(8.1 + i * 0.25, 8.5, fz + 0.551), P(8.1 + i * 0.25, 9.3, fz + 0.551), gray(18));
    // Flex cable bracket
    dev.box(ctx, V, 13.25, 2.5, fz, 13.95, 3.9, fz + 0.9, 46);

    // Lower platter (just its rim shows)
    extrude(ringXY(C[0], C[1], PR, 64), fz + 0.1, fz + 0.24, gray(26), gray(34));
    // Top platter: edge, reflective face, data, grooves
    extrude(ringXY(C[0], C[1], PR, 64), pz - 0.12, pz, gray(40), null);
    const top = circ(C[0], C[1], PR, pz, 72);
    const pc = P(C[0], C[1], pz);
    let face = gray(30);
    if (ctx.createConicGradient) {
      face = ctx.createConicGradient(-0.6, pc[0], pc[1]);
      [
        [0, 26],
        [0.1, 66],
        [0.22, 28],
        [0.5, 30],
        [0.6, 58],
        [0.74, 26],
        [1, 26],
      ].forEach(([o, g]) => face.addColorStop(o, gray(g)));
    }
    poly(ctx, top, face);

    const band = ((R1 - R0) / RINGS) * PR;
    ctx.lineWidth = band * V.s * 0.6;
    ctx.lineCap = "butt";
    for (const s of sectors) {
      dev.step(s, now, reduce);
      const r = (R0 + ((R1 - R0) * (s.ring + 0.5)) / RINGS) * PR;
      const pts = dev.arc(V, C[0], C[1], r, pz + 0.002, s.a0 + rot + 0.02, s.a1 + rot - 0.02, 5);
      ctx.beginPath();
      pts.forEach((p, i) => (i ? ctx.lineTo(p[0], p[1]) : ctx.moveTo(p[0], p[1])));
      ctx.strokeStyle = gray(dev.cellGray(s), 0.9);
      ctx.stroke();
    }
    for (let k = 0; k <= RINGS; k += 3)
      poly(
        ctx,
        circ(C[0], C[1], (R0 + ((R1 - R0) * k) / RINGS) * PR, pz + 0.003, 72),
        null,
        "rgba(255,255,255,0.05)",
      );
    poly(ctx, top, null, "rgba(255,255,255,0.22)", 1);
    if (busy && headR < PR * 0.97)
      poly(ctx, circ(C[0], C[1], headR, pz + 0.004, 72), null, "rgba(255,255,255,0.14)");

    // Clamp and spindle
    extrude(ringXY(C[0], C[1], 1.05, 32), pz, pz + 0.16, gray(46), gray(70), gray(92, 0.6));
    for (let i = 0; i < 6; i++) {
      const a = rot + (i / 6) * TAU;
      poly(
        ctx,
        circ(C[0] + 0.7 * Math.cos(a), C[1] + 0.7 * Math.sin(a), 0.1, pz + 0.17, 10),
        gray(22),
        gray(110, 0.7),
      );
    }
    poly(ctx, circ(C[0], C[1], 0.24, pz + 0.18, 16), gray(120), gray(160, 0.6));

    // Parking ramp at the platter edge
    const pt = armAngle(PARK);
    const rx = PIV[0] + Math.cos(pt) * ARM,
      ry = PIV[1] + Math.sin(pt) * ARM;
    dev.box(ctx, V, rx - 0.55, ry - 0.3, fz, rx + 0.5, ry + 0.3, az - 0.05, 54);

    // Actuator
    if (busy && Math.abs(headR - headT) < 0.04) headT = 1.7 + rnd() * (PR * 0.93 - 1.7);
    if (!busy) headT = PARK;
    headR = discKit.ease(headR, headT, reduce ? 1 : 0.05);
    const th = armAngle(headR);
    const u = [Math.cos(th), Math.sin(th)],
      v = [-u[1], u[0]];
    const xy = (d, w) => [PIV[0] + u[0] * d + v[0] * w, PIV[1] + u[1] * d + v[1] * w];
    const at = (d, w, z = az) => P(...xy(d, w), z);

    // Flex cable from the arm to its bracket
    const fa = at(-0.3, -0.95, az - 0.1),
      fc = P(13.6, 4.6, fz + 0.6),
      fb = P(13.3, 3.2, fz + 0.6);
    ctx.beginPath();
    ctx.moveTo(fa[0], fa[1]);
    ctx.quadraticCurveTo(fc[0], fc[1], fb[0], fb[1]);
    ctx.lineCap = "round";
    ctx.strokeStyle = gray(58);
    ctx.lineWidth = 0.42 * V.s;
    ctx.stroke();
    ctx.strokeStyle = gray(96, 0.6);
    ctx.lineWidth = 1;
    ctx.stroke();
    ctx.lineCap = "butt";

    // Voice coil, then the magnet that covers it
    const coil = [at(-0.7, 0.55), at(-2.0, 0.95), at(-2.35, 0), at(-2.0, -0.95), at(-0.7, -0.55)];
    poly(ctx, coil, gray(16), gray(118), 0.16 * V.s);
    const mag = [];
    const mc = Math.atan2(9.4 - PIV[1], 13.8 - PIV[0]);
    for (let i = 0; i <= 12; i++) {
      const a = mc - 0.62 + (i / 12) * 1.24;
      mag.push([PIV[0] + 2.15 * Math.cos(a), PIV[1] + 2.15 * Math.sin(a)]);
    }
    for (let i = 12; i >= 0; i--) {
      const a = mc - 0.62 + (i / 12) * 1.24;
      mag.push([PIV[0] + 1.05 * Math.cos(a), PIV[1] + 1.05 * Math.sin(a)]);
    }
    extrude(mag, az + 0.08, az + 0.42, gray(30), gray(52), gray(80, 0.5));
    for (const f of [0.25, 0.75]) {
      const a = mc - 0.62 + f * 1.24;
      poly(
        ctx,
        circ(PIV[0] + 1.6 * Math.cos(a), PIV[1] + 1.6 * Math.sin(a), 0.11, az + 0.43, 10),
        gray(26),
        gray(100, 0.7),
      );
    }

    // Arm body with a lightening cut-out, flexure, slider
    poly(
      ctx,
      [
        at(-0.6, 0.78),
        at(0.8, 0.64),
        at(ARM - 1.9, 0.26),
        at(ARM - 1.9, -0.26),
        at(0.8, -0.64),
        at(-0.6, -0.78),
      ],
      gray(92),
      gray(46),
    );
    poly(
      ctx,
      [
        at(1.4, 0.32, az + 0.001),
        at(3.7, 0.16, az + 0.001),
        at(3.7, -0.16, az + 0.001),
        at(1.4, -0.32, az + 0.001),
      ],
      gray(28),
    );
    poly(
      ctx,
      [
        at(ARM - 2.05, 0.2, az + 0.01),
        at(ARM - 0.15, 0.07, az + 0.01),
        at(ARM - 0.15, -0.07, az + 0.01),
        at(ARM - 2.05, -0.2, az + 0.01),
      ],
      gray(138),
      gray(70),
    );
    line(at(ARM - 1.95, 0, az + 0.02), at(ARM - 0.25, 0, az + 0.02), gray(90));
    poly(
      ctx,
      [
        at(ARM - 0.2, 0.1, az + 0.03),
        at(ARM + 0.1, 0.1, az + 0.03),
        at(ARM + 0.1, -0.1, az + 0.03),
        at(ARM - 0.2, -0.1, az + 0.03),
      ],
      gray(210),
    );
    // Pivot bearing
    extrude(ringXY(PIV[0], PIV[1], 0.86, 28), fz, az + 0.2, gray(40), gray(74), gray(110, 0.6));
    poly(ctx, circ(PIV[0], PIV[1], 0.3, az + 0.21, 16), gray(34), gray(120, 0.7));
    ctx.restore();

    // Cavity lip and cover screws
    ctx.beginPath();
    for (const w of walls) {
      const a = P(w.a[0], w.a[1], H),
        b = P(w.b[0], w.b[1], H);
      ctx.moveTo(a[0], a[1]);
      ctx.lineTo(b[0], b[1]);
    }
    ctx.strokeStyle = "rgba(255,255,255,0.1)";
    ctx.lineWidth = 1;
    ctx.stroke();
    for (const [x, y] of [
      [0.3, 0.3],
      [L - 0.3, 0.3],
      [L - 0.3, WD - 0.3],
      [0.3, WD - 0.3],
      [7.0, 0.24],
      [7.0, WD - 0.24],
      [L - 0.27, WD / 2],
      [0.3, WD / 2],
    ]) {
      poly(ctx, circ(x, y, 0.17, H + 0.01, 14), gray(30), gray(96));
      poly(ctx, circ(x, y, 0.06, H + 0.012, 8), gray(12));
    }
    requestAnimationFrame(frame);
  }
  requestAnimationFrame(frame);

  const a = dev.api(sectors, rnd);
  return {
    reset() {
      busy = false;
      a.reset();
    },
    mark(i) {
      busy = true;
      a.mark(i);
    },
    clear(i) {
      busy = i > 0;
      a.clear(i);
    },
  };
};
