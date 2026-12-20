// Open drive, in centimetres. X runs along the case, +Y faces the viewer, Z is up.
(() => {
  const TAU = Math.PI * 2,
    { sin, cos, hypot } = Math;
  const L = 14.6,
    W = 10.2,
    H = 2.6,
    floor = 1.35;
  const cx = 5.35,
    cy = 5.1,
    radius = 4.35,
    surface = 1.95;
  const px = 11.9,
    py = 7,
    arm = 6.4,
    az = 2.23,
    park = radius + 0.95;
  const distance = hypot(cx - px, cy - py);
  const angle = (r) =>
    Math.atan2(cy - py, cx - px) +
    Math.acos((distance * distance + arm * arm - r * r) / (2 * distance * arm));

  // Return the synchronous interface even while the original renderer is loading.
  function fallback(host, cats, options) {
    const pending = [];
    let disc;
    const script = document.createElement("script");
    script.src = "/v/hdd.js";
    script.onload = () => {
      disc = window.createDisc(host, cats, options);
      for (const [name, i] of pending) disc[name](i);
      pending.length = 0;
    };
    document.head.appendChild(script);
    const call = (name, i) => (disc ? disc[name](i) : pending.push([name, i]));
    return {
      reset: () => call("reset"),
      mark: (i) => call("mark", i),
      clear: (i) => call("clear", i),
    };
  }

  window.createDisc = (host, cats, { reduce }) => {
    const canvas = document.createElement("canvas");
    const gl = canvas.getContext("webgl", {
      alpha: true,
      antialias: true,
      premultipliedAlpha: true,
    });
    if (gl) {
      try {
        return drive(gl, host, cats, reduce);
      } catch (error) {
        console.warn("WebGL drive unavailable", error);
        canvas.remove();
      }
    }
    return fallback(host, cats, { reduce });
  };

  // The three passes share geometry. The light sees a height map, the mirror
  // sees the hardware from below the platter, and the eye sees the whole drive.
  const vertex = `
    attribute vec3 position, normal;
    attribute vec2 finish;
    uniform vec4 model; // cos, sin, translation.xy
    uniform vec3 eye, right, up, back;
    uniform vec4 lens;
    uniform mediump int pass;
    varying vec3 p, n;
    varying vec2 mat;
    mat2 rotation() { return mat2(model.x, model.y, -model.y, model.x); }
    vec2 lightUV(vec3 q) {
      return (q.xy + q.z * vec2(.38, .48) + vec2(1.0)) / vec2(18., 14.);
    }
    void main() {
      p = vec3(rotation() * position.xy + model.zw, position.z);
      n = vec3(rotation() * normal.xy, normal.z);
      mat = finish;
      if (pass == 0) {
        gl_Position = vec4(lightUV(p) * 2. - 1., 1. - p.z * .6, 1.);
      } else {
        vec3 q = p;
        if (pass == 1) q.z = 3.9 - q.z;
        vec3 v = q - eye;
        float w = -dot(back, v);
        vec2 xy = vec2(dot(right, v), dot(up, v));
        gl_Position = vec4(xy * lens.xy + w * lens.zw, 1.5 * w - 42., w);
      }
    }`;

  const fragment = `
    precision highp float;
    varying vec3 p, n;
    varying vec2 mat;
    uniform mediump int pass;
    uniform vec3 eye;
    uniform vec2 resolution;
    uniform sampler2D shadows, mirror, cells;
    uniform float spin, track;
    uniform vec3 power; // case reveal, startup reflection, spindle speed
    const vec2 center = vec2(5.35, 5.1);
    const float tau = 6.28318530718;

    float visibility(vec3 N) {
      vec2 uv = (p.xy + p.z * vec2(.38, .48) + vec2(1.)) / vec2(18., 14.);
      float occ = 0.;
      vec2 d = vec2(.0036, 0.);
      for (int i = 0; i < 12; ++i) {
        float z = texture2D(shadows, uv + d * sqrt((float(i) + .5) / 12.)).r * 3.;
        occ += smoothstep(.032, .10, z - p.z);
        d = mat2(-.7374, .6755, -.6755, -.7374) * d;
      }
      return 1. - occ * (.055 * max(N.z, .35));
    }
    float grain(float x) {
      return fract(sin(mod(floor(x), 1024.) * 31.27) * 4375.15) - .5;
    }
    // Long studio lights reflected in the metal.
    float strip(float x, float width, float feather) {
      return 1. - smoothstep(width, width + feather, abs(x));
    }
    float studio(vec3 R, float blur) {
      float u = R.x - .33 * R.y;
      return .06 + .78 * strip(u - .49, .025, .04 + blur)
                 + .32 * strip(u - .77, .05, .09 + blur)
                 + .7 * strip(u + .58, .08, .08 + blur)
                 + .4 * strip(R.y - .23, .03, .14 + blur);
    }

    float platter(vec3 R) {
      vec2 v = p.xy - center;
      float r = length(v);
      vec2 dir = v / max(.001, r);
      float fan = abs(dot(dir, normalize(vec2(.84, -.54) + .5 * R.xy)));
      float sheen = .09 + .24 * pow(fan, 8.) + .19 * pow(fan, 70.)
                    + .45 * studio(R, .028) + .045 * grain(r * 115.);
      // A softbox crosses the platter as the motor comes up to speed.
      float sweep = strip(R.x - .33 * R.y - mix(.37, .77, power.y), .009, .055);
      sheen *= .76 + .24 * power.z;
      // One texel per sector. Filter only the rounded pixel footprint of
      // the radial and angular edges, keeping category values independent.
      float row = (r / 4.35 - .3) * (12. / .65);
      float k = clamp(floor(row), 0., 11.);
      float count = 18. + k * 4.;
      float col = fract((atan(v.y, v.x) - spin) / tau) * count;
      float g = texture2D(cells, (vec2(floor(col), k) + .5) / vec2(64., 12.)).r;
      float aa = clamp(fwidth(r) * .52, .006, .06);
      float radial = (.31 - abs(fract(row) - .5)) * .2356;
      float angular = (min(fract(col), 1. - fract(col)) * tau / count - .02) * r;
      float mask = smoothstep(-aa, aa, min(radial, angular));
      if (row < 0. || row >= 12.) mask = 0.;
      float c = mix(sheen, g * .92 + sheen * .38 - .035, mask);
      c += .09 * strip(abs(fract(row / 3. + .5) - .5) * .707, .004, aa)
           * step(-.1, row) * step(row, 12.1);
      c += .23 * strip(r - track, .009, aa);
      c += .34 * sweep * (1. - .45 * mask);
      vec4 reflected = texture2D(mirror, gl_FragCoord.xy / resolution);
      return c * (1. - .78 * reflected.a) + reflected.r * .56;
    }

    void main() {
      if (pass == 0) {
        gl_FragColor = vec4(p.z / 3., 0., 0., 1.);
        return;
      }
      if (pass == 1 && p.z <= 1.951) discard;
      if (mat.y < -.5) {
        // Rounded rectangular contact shadow on transparent black.
        vec2 d = abs(p.xy - vec2(7.43, 5.28)) - vec2(6.93, 4.73);
        float s = max(0., length(max(d, 0.)) - .33);
        gl_FragColor = vec4(0., 0., 0., .94 * exp(-2.2 * s * s));
        return;
      }
      vec3 N = normalize(n);
      vec3 camera = eye;
      if (pass == 1) camera.z = 3.9 - camera.z;
      vec3 V = normalize(camera - p);
      vec3 R = reflect(-V, N);
      float light = visibility(N);
      float c;
      if (mat.y > 1.5) {
        c = platter(R) * light;
      } else {
        float diffuse = max(0., dot(N, normalize(vec3(-.38, -.48, 1.))));
        float rim = pow(max(0., 1. - abs(dot(V, N))), 3.);
        float brush = grain(145. * (p.y + .05 * p.x + 1.8 * p.z));
        // Turned parts carry circular tool marks around their bearings.
        vec2 hub = p.xy - center, pivot = p.xy - vec2(11.9, 7.);
        if (length(hub) < 1.11 || length(pivot) < .87) {
          vec2 offset = length(hub) < 1.11 ? hub : pivot;
          brush = grain(length(offset) * 114.) +
                  2.4 * pow(abs(dot(normalize(offset), normalize(R.xy))), 10.);
        }
        float spec = studio(R, .135) + .35 * rim;
        // A broad grazing light rolls across the long front rail.
        spec += .65 * max(0., N.y) * strip(R.x - .3, .025, .2);
        spec += .32 * strip(R.z - .53, .018, .095);
        c = mat.x * (.49 + .54 * diffuse + mat.y * (spec + .14 * brush));
        c *= light;
      }
      if (pass == 2 && power.x < 1.) {
        // The narrow machined bevels catch the light before the flat faces.
        float bevel = smoothstep(.1, .5, N.z) * (1. - smoothstep(.85, .99, N.z));
        float edge = bevel * mat.x * light * smoothstep(0., .3, power.x);
        c = mix(edge, c, smoothstep(.12, 1., power.x));
      }
      gl_FragColor = vec4(vec3(clamp(c, 0., 1.)), 1.);
    }`;

  function renderer(gl) {
    const program = gl.createProgram();
    function attach(type, source) {
      const shader = gl.createShader(type);
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS))
        throw Error(gl.getShaderInfoLog(shader));
      gl.attachShader(program, shader);
      gl.deleteShader(shader);
    }
    const derivatives = gl.getExtension("OES_standard_derivatives");
    attach(gl.VERTEX_SHADER, vertex);
    attach(
      gl.FRAGMENT_SHADER,
      derivatives
        ? "#extension GL_OES_standard_derivatives : enable\n" + fragment
        : fragment.replace("fwidth(r)", "0.04"),
    );
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS))
      throw Error(gl.getProgramInfoLog(program));
    gl.useProgram(program);
    gl.enable(gl.DEPTH_TEST);
    gl.disable(gl.DITHER);
    const u = {};
    for (const name of [
      "model",
      "eye",
      "right",
      "up",
      "back",
      "lens",
      "pass",
      "resolution",
      "shadows",
      "mirror",
      "cells",
      "spin",
      "track",
      "power",
    ])
      u[name] = gl.getUniformLocation(program, name);
    const attributes = ["position", "normal", "finish"].map((name) =>
      gl.getAttribLocation(program, name),
    );
    attributes.forEach((i) => gl.enableVertexAttribArray(i));

    function texture(unit, filter) {
      const tex = gl.createTexture();
      gl.activeTexture(gl.TEXTURE0 + unit);
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, filter);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, filter);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      return tex;
    }
    function target(unit, filter) {
      const tex = texture(unit, filter),
        fb = gl.createFramebuffer(),
        depth = gl.createRenderbuffer();
      gl.bindFramebuffer(gl.FRAMEBUFFER, fb);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0);
      gl.bindRenderbuffer(gl.RENDERBUFFER, depth);
      gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, depth);
      return {
        resize(w, h) {
          gl.activeTexture(gl.TEXTURE0 + unit);
          gl.bindTexture(gl.TEXTURE_2D, tex);
          gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
          gl.bindRenderbuffer(gl.RENDERBUFFER, depth);
          gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT16, w, h);
          gl.bindFramebuffer(gl.FRAMEBUFFER, fb);
          if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE)
            throw Error("Incomplete render target");
        },
        fb,
      };
    }
    const shadow = target(0, gl.NEAREST),
      reflection = target(1, gl.LINEAR);
    shadow.resize(768, 600);
    texture(2, gl.NEAREST);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.LUMINANCE, 64, 12, 0, gl.LUMINANCE, gl.UNSIGNED_BYTE, null);
    gl.uniform1i(u.cells, 2);

    function mesh(build, dynamic = false) {
      const buffer = gl.createBuffer();
      let count;
      function update(...args) {
        const data = [];
        build(new Mesh(data), ...args);
        count = data.length / 8;
        gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
        gl.bufferData(
          gl.ARRAY_BUFFER,
          new Float32Array(data),
          dynamic ? gl.DYNAMIC_DRAW : gl.STATIC_DRAW,
        );
      }
      if (!dynamic) update();
      function draw(x = 0, y = 0, a = 0) {
        gl.uniform4f(u.model, cos(a), sin(a), x, y);
        gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
        attributes.forEach((loc, i) =>
          gl.vertexAttribPointer(loc, i === 2 ? 2 : 3, gl.FLOAT, false, 32, i * 12),
        );
        gl.drawArrays(gl.TRIANGLES, 0, count);
      }
      return { update, draw };
    }

    function begin(pass, w, h) {
      // Unused samplers must never point to the current framebuffer.
      gl.uniform1i(u.shadows, pass === 0 ? 2 : 0);
      gl.uniform1i(u.mirror, pass === 2 ? 1 : 2);
      gl.uniform1i(u.pass, pass);
      gl.bindFramebuffer(gl.FRAMEBUFFER, [shadow.fb, reflection.fb, null][pass]);
      gl.viewport(0, 0, w, h);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    }
    return { mesh, begin, u, reflection };
  }

  const arc = (x, y, r, a, end, steps) =>
    Array.from({ length: steps + 1 }, (_, i) => {
      const t = a + ((end - a) * i) / steps;
      return [x + r * cos(t), y + r * sin(t)];
    });
  const circle = (x, y, r, steps = 48) => arc(x, y, r, 0, TAU, steps).slice(0, -1);
  function rect(x, y, X, Y, r = 0) {
    if (!r)
      return [
        [x, y],
        [X, y],
        [X, Y],
        [x, Y],
      ];
    return [
      [X - r, y + r],
      [X - r, Y - r],
      [x + r, Y - r],
      [x + r, y + r],
    ].flatMap(([a, b], i) => arc(a, b, r, ((i - 1) * TAU) / 4, (i * TAU) / 4, 8));
  }

  // A finish is [gray level, specular strength]. All normals are in model space.
  class Mesh {
    constructor(data) {
      this.data = data;
    }
    face(points, finish, normal) {
      if (!normal) {
        const [a, b, c] = points;
        const [x, y, z] = b.map((v, i) => v - a[i]),
          [X, Y, Z] = c.map((v, i) => v - a[i]);
        normal = [y * Z - z * Y, z * X - x * Z, x * Y - y * X];
        const len = hypot(...normal);
        if (!len) return;
        normal = normal.map((v) => v / len);
      }
      const add = (pt) => this.data.push(...pt, ...normal, finish[0] / 255, finish[1]);
      for (let i = 2; i < points.length; i++) {
        add(points[0]);
        add(points[i - 1]);
        add(points[i]);
      }
    }
    cap(path, z, finish) {
      this.face(
        path.map((p) => [...p, z]),
        finish,
        [0, 0, 1],
      );
    }
    // Join contours to form a wall, bevel or the flat surface around an opening.
    strip(a, za, b, zb, finish, closed = true) {
      for (let i = 0; i < a.length - (closed ? 0 : 1); i++) {
        const j = (i + 1) % a.length;
        this.face(
          [
            [...a[i], za],
            [...a[j], za],
            [...b[j], zb],
            [...b[i], zb],
          ],
          finish,
          za === zb ? [0, 0, 1] : null,
        );
      }
    }
    solid(path, z, Z, finish) {
      this.strip(path, z, path, Z, finish);
      this.cap(path, Z, finish);
      this.face(
        path.map((p) => [...p, z]),
        finish,
        [0, 0, -1],
      );
    }
    box(x, y, z, X, Y, Z, g, r = 0, gloss = 0.45) {
      this.solid(rect(x, y, X, Y, r), z, Z, [g, gloss]);
    }
    // Turn a stepped profile on the lathe. Each row describes the edge
    // and finish at the end of one cut, working inward from the outside.
    turn(x, y, profile, steps = 48) {
      let prev, height;
      for (const [r, z, g, spec = 0.8] of profile) {
        const path = circle(x, y, r, steps);
        if (prev) {
          if (r === 0) this.cap(prev, z, [g, spec]);
          else this.strip(prev, height, path, z, [g, spec]);
        }
        prev = path;
        height = z;
      }
    }
    screw(x, y, z, r) {
      this.turn(
        x,
        y,
        [
          [r, z],
          [r * 0.86, z + 0.024, 145],
          [r * 0.8, z + 0.027, 18],
          [r * 0.68, z + 0.036, 91],
          [r * 0.38, z + 0.036, 67],
          [r * 0.31, z + 0.029, 34],
          [0, z + 0.029, 7],
        ],
        12,
      );
    }
  }

  // Intersection of the circular platter recess and the two rounded corners
  // of the actuator recess. Offset both radii together for the machined lip.
  function pocket(offset) {
    const R = 4.65 + offset,
      r = 1.2 + offset;
    const dx = 8.6 - cx,
      dy = cy - 1.75,
      d = hypot(dx, dy);
    const a = Math.atan2(dy, dx) + Math.acos((d * d + R * R - r * r) / (2 * d * R));
    const b = Math.atan2(R * sin(a) - dy, R * cos(a) - dx);
    return [
      ...arc(12.85, 8.45, r, 0, TAU / 4, 10),
      ...arc(8.6, 8.45, r, TAU / 4, b, 7),
      ...arc(cx, cy, R, a, TAU - a, 144),
      ...arc(8.6, 1.75, r, -b, -TAU / 4, 7).slice(1),
      ...arc(12.85, 1.75, r, -TAU / 4, 0, 10),
    ];
  }

  // Triangulate the top rim by sampling both outlines on the same rays.
  function rim(m, outer, inner) {
    const origin = [8.6, cy];
    const angles = [...outer, ...inner]
      .map(([x, y]) => Math.atan2(y - cy, x - origin[0]))
      .sort((a, b) => a - b);
    function sample(path) {
      return angles.map((a) => {
        const dx = cos(a),
          dy = sin(a);
        for (let i = 0; i < path.length; i++) {
          const [x, y] = path[i],
            [X, Y] = path[(i + 1) % path.length];
          const det = dx * (Y - y) - dy * (X - x);
          if (det <= 0) continue;
          const t = ((x - origin[0]) * dy - (y - cy) * dx) / det;
          if (t >= -1e-7 && t <= 1.0000001) return [x + (X - x) * t, y + (Y - y) * t];
        }
        throw Error("Open rim");
      });
    }
    m.strip(sample(outer), H, sample(inner), H, [67, 0.68]);
  }

  function chassis(m) {
    const outline = (inset) => rect(inset, inset, L - inset, W - inset, 0.34 - inset);
    m.solid(outline(0.1), 0.02, 0.29, [19, 0.35]); // PCB
    m.solid(outline(0.04), 0.26, floor, [23, 0.28]);
    m.strip(outline(0.08), 0.28, outline(0), 0.38, [46, 0.8]);
    m.strip(outline(0), 0.38, outline(0), H - 0.11, [51, 0.51]);
    m.strip(outline(0), H - 0.11, outline(0.02), H - 0.05, [90, 0.85]);
    m.strip(outline(0.02), H - 0.05, outline(0.09), H, [119, 0.95]);
    m.strip(outline(0.09), H, outline(0.135), H, [67, 0.65]);
    m.strip(outline(0.135), H, outline(0.17), H, [17, 0.35]);
    const cavity = pocket(0),
      lip = pocket(0.065);
    rim(m, outline(0.17), lip);
    m.strip(cavity, H - 0.07, cavity, floor, [41, 0.52]);
    m.strip(lip, H, cavity, H - 0.07, [117, 0.9]);
    m.strip(pocket(-0.035), floor + 0.035, cavity, floor, [15, 0.3]);
    for (const [x, y] of [
      [0.33, 0.33],
      [L - 0.33, 0.33],
      [L - 0.33, W - 0.33],
      [0.33, W - 0.33],
      [7, 0.265],
      [7, W - 0.265],
      [L - 0.27, cy],
      [0.3, cy],
    ])
      m.screw(x, y, H, 0.2);

    // Recessed mounting holes in the long rail and contacts on the short end.
    for (const x of [2.6, 7.3, 12]) {
      const ring = (r, y) => circle(x, 1.05, r, 24).map(([a, b]) => [a, y, b]);
      const outer = ring(0.235, W + 0.003),
        mid = ring(0.19, W + 0.022),
        inner = ring(0.145, W + 0.006);
      for (let i = 0; i < 24; i++) {
        const j = (i + 1) % 24;
        m.face([outer[j], outer[i], mid[i], mid[j]], [75, 0.9]);
        m.face([mid[j], mid[i], inner[i], inner[j]], [29, 0.7]);
      }
      m.face(inner, [5, 0.15], [0, 1, 0]);
    }
    for (const [y, Y, count] of [
      [1.3, 3.5, 7],
      [3.9, 7.4, 15],
    ]) {
      m.box(-0.04, y, 0.51, 0.02, Y, 1.49, 65);
      m.box(-0.055, y + 0.05, 0.56, 0, Y - 0.05, 1.44, 6);
      m.box(-0.08, y + 0.2, 0.84, 0, Y - 0.2, 1.07, 42);
      m.box(-0.08, y + 0.2, 0.84, 0, y + 0.31, 1.28, 42);
      for (let j = 0; j < count; j++) {
        const v = y + 0.4 + ((Y - y - 0.68) * j) / count;
        m.box(-0.095, v, 0.93, -0.079, v + 0.075, 1.09, 143);
      }
    }
    m.box(-0.03, 7.75, 0.52, 0.02, 9.08, 1.47, 8);
    for (let i = 0; i < 4; i++)
      for (const z of [0.8, 1.15]) {
        m.box(-0.125, 7.9 + i * 0.3, z - 0.05, 0, 8 + i * 0.3, z + 0.05, 133);
      }

    // Lower disc, platter edge, and reflective recording surface.
    m.turn(
      cx,
      cy,
      [
        [radius, 1.45],
        [radius, 1.565, 64],
        [4.32, 1.59, 112],
        [0, 1.59, 49],
      ],
      160,
    );
    m.turn(
      cx,
      cy,
      [
        [radius, 1.83],
        [radius, 1.919, 80],
        [4.321, surface, 159],
        [4.28, surface, 96],
        [0, surface, 0, 2],
      ],
      192,
    );

    // Pleated recirculation filter and flex-cable connector.
    m.box(8.1, 8.45, floor, 9.6, 9.35, 1.87, 41, 0.09);
    for (let i = 0; i < 6; i++)
      m.box(8.14 + i * 0.24, 8.51, 1.87, 8.32 + i * 0.24, 9.29, 1.91, 69, 0.04);
    m.box(13.25, 2.5, floor, 13.95, 3.9, 2.25, 58, 0.09);
    m.box(13.38, 2.7, 2.25, 13.84, 3.67, 2.29, 20, 0.03);
    for (let i = 0; i < 7; i++)
      m.box(13.43, 2.76 + i * 0.13, 2.29, 13.76, 2.82 + i * 0.13, 2.32, 112);

    // Head unloading ramp and guide rails.
    const rx = px + arm * cos(angle(park)),
      ry = py + arm * sin(angle(park));
    m.box(rx - 0.55, ry - 0.3, floor, rx + 0.5, ry + 0.3, az - 0.115, 77, 0.09);
    for (const x of [rx - 0.43, rx + 0.27])
      m.box(x, ry - 0.26, az - 0.115, x + 0.1, ry + 0.24, az + 0.03, 105, 0.045);
    m.screw(rx + 0.4, ry - 0.1, az - 0.115, 0.085);

    // Fixed magnet over the moving coil.
    const mc = Math.atan2(2.4, 1.9);
    const edge = (r, inset = 0) => arc(px, py, r, mc - 0.62 + inset, mc + 0.62 - inset, 36);
    const mag = (inset) => [
      ...edge(2.15 - inset, inset * 0.5),
      ...edge(1.05 + inset, inset * 0.5).reverse(),
    ];
    m.strip(mag(0), az + 0.08, mag(0), az + 0.36, [51, 0.65]);
    m.strip(mag(0), az + 0.36, mag(0.06), az + 0.42, [136, 0.95]);
    m.strip(edge(2.09, 0.03), az + 0.42, edge(1.11, 0.03), az + 0.42, [77, 0.75], false);
    for (const a of [mc - 0.31, mc + 0.31])
      m.screw(px + 1.6 * cos(a), py + 1.6 * sin(a), az + 0.42, 0.16);

    m.turn(
      px,
      py,
      [
        [0.86, floor],
        [0.86, az + 0.13, 56],
        [0.79, az + 0.2, 145],
        [0.68, az + 0.2, 91],
        [0.64, az + 0.18, 29],
        [0.58, az + 0.18, 18],
        [0.55, az + 0.21, 134],
        [0.33, az + 0.21, 91],
        [0.28, az + 0.17, 43],
        [0, az + 0.17, 34],
      ],
      72,
    );
    m.screw(px, py, az + 0.17, 0.24);
  }

  function spindle(m) {
    m.turn(
      0,
      0,
      [
        [1.1, surface],
        [1.1, 2.01, 49],
        [1.04, 2.07, 155],
        [0.98, 2.07, 82],
        [0.95, 2.11, 150],
        [0.46, 2.11, 107],
        [0.42, 2.09, 45],
        [0.35, 2.09, 72],
        [0.31, 2.15, 143],
        [0.24, 2.15, 105],
        [0.22, 2.17, 154],
        [0, 2.17, 117],
      ],
      96,
    );
    for (let i = 0; i < 6; i++)
      m.screw(0.71 * cos((i * TAU) / 6), 0.71 * sin((i * TAU) / 6), 2.11, 0.144);
  }

  function actuator(m) {
    const coil = (scale) =>
      [
        [-0.62, -0.48],
        [-2, -0.95],
        [-2.35, 0],
        [-2, 0.95],
        [-0.62, 0.48],
      ].map(([x, y]) => [-1.5 + (x + 1.5) * scale, y * scale]);
    m.solid(coil(1).reverse(), az - 0.22, az - 0.08, [20, 0.4]);
    for (const s of [1, 0.93, 0.86])
      m.strip(coil(s), az - 0.079, coil(s - 0.048), az - 0.079, [112, 0.93]);

    // Tapered arm with a through-cut and polished bevels on both edges.
    const outside = [
      [-0.38, -0.75],
      [4.5, -0.26],
      [4.5, 0.26],
      [-0.38, 0.75],
    ];
    const top = [
      [-0.33, -0.69],
      [4.45, -0.21],
      [4.45, 0.21],
      [-0.33, 0.69],
    ];
    const hole = [
      [1.4, -0.32],
      [3.7, -0.16],
      [3.7, 0.16],
      [1.4, 0.32],
    ];
    const bevel = [
      [1.35, -0.37],
      [3.75, -0.2],
      [3.75, 0.2],
      [1.35, 0.37],
    ];
    m.strip(outside, az - 0.15, outside, az - 0.045, [54, 0.65]);
    m.strip(outside, az - 0.045, top, az, [156, 0.98]);
    m.strip(top, az, bevel, az, [110, 0.87]);
    m.strip(bevel, az, hole, az - 0.04, [91, 0.85]);
    m.strip(hole, az - 0.04, hole, az - 0.15, [43, 0.7]);
    m.strip(outside, az - 0.15, hole, az - 0.15, [40, 0.3]);
    m.solid(
      [
        [4.35, -0.2],
        [6.25, -0.07],
        [6.25, 0.07],
        [4.35, 0.2],
      ],
      az - 0.07,
      az + 0.018,
      [143, 0.7],
    );
    m.box(4.44, -0.027, az + 0.018, 6.17, 0.027, az + 0.029, 64);
    m.screw(4.49, 0, az + 0.03, 0.099);
    m.box(6.2, -0.105, az - 0.102, 6.5, 0.105, az + 0.044, 182, 0.028);
  }

  function cable(m, a) {
    const x = px - 0.3 * cos(a) + 0.95 * sin(a),
      y = py - 0.3 * sin(a) - 0.95 * cos(a);
    const point = (t, w) => {
      const f = (1 - t) * (1 - t),
        g = 2 * t * (1 - t);
      return [
        f * x + g * 13.6 + t * t * 13.35 + w,
        f * y + g * 4.6 + t * t * 3.2,
        1.95 + 0.18 * f + 0.34 * g,
      ];
    };
    for (let i = 0; i < 20; i++) {
      const t = i / 20,
        u = (i + 1) / 20;
      for (const [left, right, g] of [
        [-0.21, -0.16, 95],
        [-0.16, -0.025, 46],
        [-0.025, 0.025, 96],
        [0.025, 0.16, 46],
        [0.16, 0.21, 95],
      ]) {
        m.face([point(t, left), point(u, left), point(u, right), point(t, right)], [g, 0.56]);
      }
    }
  }

  // Fit projected corners, including perspective divide, without distorting
  // the drive as the host changes aspect ratio.
  function camera(gl, u, yaw, width, height) {
    const tilt = 0.91,
      d = 43;
    const right = [cos(yaw), -sin(yaw), 0];
    const up = [-sin(yaw) * cos(tilt), -cos(yaw) * cos(tilt), sin(tilt)];
    const back = [sin(yaw) * sin(tilt), cos(yaw) * sin(tilt), cos(tilt)];
    const eye = [L / 2, W / 2, H / 2].map((v, i) => v + d * back[i]);
    gl.uniform3fv(u.eye, eye);
    gl.uniform3fv(u.right, right);
    gl.uniform3fv(u.up, up);
    gl.uniform3fv(u.back, back);
    const xs = [],
      ys = [];
    for (const x of [0, L])
      for (const y of [0, W])
        for (const z of [0, H]) {
          const dot = (axis) =>
            (x - eye[0]) * axis[0] + (y - eye[1]) * axis[1] + (z - eye[2]) * axis[2];
          xs.push(-dot(right) / dot(back));
          ys.push(-dot(up) / dot(back));
        }
    const left = Math.min(...xs),
      bottom = Math.min(...ys);
    const dx = Math.max(...xs) - left,
      dy = Math.max(...ys) - bottom;
    const scale = 0.94 * Math.min(width / dx, height / dy);
    gl.uniform4f(
      u.lens,
      (2 * scale) / width,
      (2 * scale) / height,
      (-(2 * left + dx) * scale) / width,
      (-(2 * bottom + dy) * scale) / height,
    );
  }

  function smooth(start, end, time) {
    const t = Math.max(0, Math.min(1, (time - start) / (end - start)));
    return t * t * (3 - 2 * t);
  }

  function drive(gl, host, cats, reduce) {
    const { canvas } = gl;
    const rnd = discKit.rng(41),
      pick = discKit.picker(cats, rnd);
    const cells = [],
      pixels = new Uint8Array(64 * 12);
    for (let k = 0; k < 12; k++) {
      const count = 18 + k * 4;
      for (let j = 0; j < count; j++)
        cells.push({ ...dev.cell(pick(), j / count), texel: k * 64 + j });
    }
    const data = dev.api(cells, rnd);
    const born = performance.now();
    let last = born,
      spin = 0,
      speed = 0;
    let bootAt = Infinity,
      shutdownAt = Infinity;
    let head = park,
      target = park,
      unloadFrom = park,
      busy = false;
    let frameId, gpu, body, clamp, lever, flex, ground, flexAngle;
    function init() {
      gpu = renderer(gl);
      body = gpu.mesh(chassis);
      clamp = gpu.mesh(spindle);
      lever = gpu.mesh(actuator);
      flex = gpu.mesh(cable, true);
      flexAngle = null;
      ground = gpu.mesh((m) => m.cap(rect(-2, -2, L + 2, W + 2), 0, [0, -1]));
      resize();
    }
    function resize() {
      const { width, height } = host.getBoundingClientRect();
      const ratio = Math.min(3, Math.max(2, window.devicePixelRatio || 1));
      canvas.width = Math.max(1, Math.round(width * ratio));
      canvas.height = Math.max(1, Math.round(height * ratio));
      gpu.reflection.resize(canvas.width, canvas.height);
      gl.uniform2f(gpu.u.resolution, canvas.width, canvas.height);
      schedule();
    }
    function schedule() {
      if (!frameId && !gl.isContextLost()) frameId = requestAnimationFrame(frame);
    }
    function frame(now) {
      frameId = 0;
      const dt = Math.min(100, Math.max(0, now - last));
      last = now;
      // reset() precedes the first keystroke by 900 ms. Only the initial
      // page entrance fades in. Subsequent cycles restart from rest.
      const boot = now - bootAt,
        shutdown = now - shutdownAt;
      const reveal = reduce ? 1 : Math.min(1, Math.max(0, (now - born) / 440));
      const sweep = reduce ? 1 : smooth(0, 660, boot);
      const coast = smooth(980, 2940, shutdown);
      const stopped = coast === 1;
      const nextSpeed = reduce ? 0 : smooth(0, 590, boot) * (1 - coast);
      // Integrate speed so motor transitions preserve the platter angle.
      spin = (spin + (0.0007 * dt * (speed + nextSpeed)) / 2) % TAU;
      speed = nextSpeed;

      if (reduce) {
        head = park;
      } else if (busy) {
        if (Math.abs(head - target) < 0.04) target = 1.7 + rnd() * (radius * 0.93 - 1.7);
        head = discKit.ease(head, target, 1 - Math.pow(0.95, dt * 0.06));
      } else if (shutdownAt !== Infinity) {
        // Finish the last track, unload onto the ramp, then let the motor coast.
        head = discKit.ease(unloadFrom, park, smooth(260, 960, shutdown));
      } else {
        // Calibrate just inside the outer tracks, then settle ready for plan.
        head = park - 2.05 * smooth(545, 765, boot) + 0.62 * smooth(765, 900, boot);
        target = head;
      }
      const a = angle(head);
      if (flexAngle === null || Math.abs(flexAngle - a) > 0.0001) {
        flex.update(a);
        flexAngle = a;
      }
      for (const cell of cells) {
        if (reduce) cell.at = 0;
        dev.step(cell, now, reduce || stopped);
        pixels[cell.texel] = Math.round(dev.cellGray(cell));
      }
      gl.activeTexture(gl.TEXTURE2);
      gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, 64, 12, gl.LUMINANCE, gl.UNSIGNED_BYTE, pixels);
      const { width, height } = canvas,
        { u, begin } = gpu;
      camera(gl, u, -0.49, width, height);
      gl.uniform3f(u.power, reveal, sweep, reduce ? 1 : speed);
      gl.uniform1f(u.spin, spin);
      gl.uniform1f(u.track, busy && head < radius * 0.97 ? head : -1);
      for (let pass = 0; pass < 3; pass++) {
        if (pass === 0) begin(pass, 768, 600);
        else begin(pass, width, height);
        body.draw();
        clamp.draw(cx, cy, spin);
        lever.draw(px, py, a);
        flex.draw();
      }
      ground.draw();
      if (!reduce && !stopped) schedule();
    }

    canvas.style.cssText = "display:block;width:100%;height:100%";
    init();
    host.appendChild(canvas);
    if (window.ResizeObserver) new ResizeObserver(resize).observe(host);
    else window.addEventListener("resize", resize);
    canvas.addEventListener("webglcontextlost", (event) => {
      event.preventDefault();
      cancelAnimationFrame(frameId);
      frameId = 0;
    });
    canvas.addEventListener("webglcontextrestored", init);
    return {
      reset() {
        busy = false;
        bootAt = performance.now();
        shutdownAt = Infinity;
        data.reset();
        schedule();
      },
      mark(i) {
        busy = true;
        shutdownAt = Infinity;
        data.mark(i);
        schedule();
      },
      clear(i) {
        busy = i > 0;
        if (!busy) {
          unloadFrom = head;
          shutdownAt = performance.now();
        }
        data.clear(i);
        schedule();
      },
    };
  }
})();
