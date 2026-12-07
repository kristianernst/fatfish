/* The orb's light, painted on a <canvas> each frame: a glass sphere (halo, Fresnel edge, specular,
   the light it focuses at its foot, a rim) round one of four interiors. A study of light and depth
   only: the shipping orb's Liquid Glass lensing is native (SwiftUI .glassEffect + Metal, FAT-28).
   State never rides on colour alone: capturing closes a ring, writing runs an arc, paused drains
   the blue to grey, stops the light and shows two bars. Reduced motion paints one still per change. */
import { reduced } from "./shared.js";

export const DIRECTIONS = {
    tidal: ["Tidal Caustic", "Cerulean caustics drift through optical glass."],
    nebula: ["Atmospheric Nebula", "Sapphire and sky-ice mist round a soft core."],
    horizon: ["Acoustic Horizon", "A clear lens whose horizon becomes the voice."],
    drop: ["Bioluminescent Drop", "A liquid sapphire core breathing ice light."],
};
export const LEAD = "nebula";

const TAU = Math.PI * 2;
const STATES = ["listening", "capturing", "writing", "paused"];
const ENERGY = { listening: 1, capturing: 0.6, writing: 0.75, paused: 0 };
const SEED = { tidal: 4.2, nebula: 2.6, horizon: 1.1, drop: 3.3 };

// Deep sapphire #0B1E3D → cerulean #3B82F6 / #60A5FA → sky-ice #93C5FD / #BAE6FD. Light lifts the
// body so the glass reads as lit glass on a pale page, not a hole in it.
const DARK = { abyss: [3, 9, 22], deep: [11, 30, 61], sapphire: [22, 58, 120], body: 0.92, halo: 1, spec: 0.65 };
const LIGHT = { abyss: [17, 42, 88], deep: [30, 70, 140], sapphire: [48, 104, 196], body: 0.95, halo: 0.55, spec: 0.8 };
const CER = [59, 130, 246], AZURE = [96, 165, 250], SKY = [147, 197, 253], ICE = [186, 230, 253], WHITE = [240, 249, 255];

const radial = (ctx, x0, y0, r0, x1, y1, r1, stops) => {
    const g = ctx.createRadialGradient(x0, y0, r0, x1, y1, r1);
    for (const [at, c] of stops) g.addColorStop(at, c);
    return g;
};
const linear = (ctx, x0, y0, x1, y1, stops) => {
    const g = ctx.createLinearGradient(x0, y0, x1, y1);
    for (const [at, c] of stops) g.addColorStop(at, c);
    return g;
};
const disc = (ctx, r, fill) => {
    ctx.fillStyle = fill;
    ctx.beginPath();
    ctx.arc(0, 0, r, 0, TAU);
    ctx.fill();
};

/* Interiors, drawn inside the sphere's clip. f: R (radius, CSS px), P (palette), c(rgb, a) (colour,
   drained toward grey as the orb pauses), t (phase: stops when paused), e (energy), v (voice, 0..1),
   gk (glow: energy plus the capture blink and the voice). */
const INTERIORS = {
    tidal(ctx, { R, P, c, t, v, gk }) {
        disc(ctx, R, radial(ctx, 0, -0.55 * R, 0, 0, -0.2 * R, 1.45 * R, [[0, c(CER, P.body)], [0.45, c(P.sapphire, P.body)], [1, c(P.abyss, P.body)]]));
        ctx.globalCompositeOperation = "lighter";
        ctx.lineCap = "round";
        const k = 0.45 + 0.55 * gk;
        for (const [f, ang] of [0.45, -0.75, 1.75].entries()) {
            for (let i = 0; i < 5; i++) {
                const off = (i - 2) * 0.46 + 0.14 * Math.sin(t * 0.5 + i * 1.7 + f * 2.2);
                const a = (0.35 + 0.65 * (0.5 + 0.5 * Math.sin(t * 0.8 + i * 2.1 + f * 1.3))) * k;
                const pts = [];
                for (let s = -1.3; s <= 1.31; s += 0.1) {
                    const y = off + (0.13 + 0.08 * v) * Math.sin(s * 3.2 + t * 1.2 + i * 2.3 + f) + 0.06 * Math.sin(s * 6.7 - t * 1.6 + i * 0.7);
                    const X = s * Math.cos(ang) - y * Math.sin(ang), Y = s * Math.sin(ang) + y * Math.cos(ang);
                    // A lens: the middle swells a little and the edge wraps away.
                    const m = 1.18 / Math.sqrt(1 + 0.8 * (X * X + Y * Y));
                    pts.push([X * m * R, Y * m * R, s]);
                }
                ctx.beginPath();
                for (const [x, y] of pts) ctx.lineTo(x, y);
                ctx.lineCap = "round";
                ctx.lineWidth = 0.12 * R;
                ctx.strokeStyle = c(SKY, 0.05 * a);
                ctx.stroke();
                // A caustic is a filament that flares and fades along its length, never a wire.
                ctx.lineCap = "butt";
                ctx.lineWidth = Math.max(0.6, 0.022 * R);
                for (let j = 1; j < pts.length; j++) {
                    const lit = Math.max(0, Math.sin(pts[j][2] * 2.1 + t * 0.9 + i * 1.3 + f * 0.8)) ** 2;
                    ctx.strokeStyle = c(ICE, (0.08 + 0.62 * lit) * a);
                    ctx.beginPath();
                    ctx.moveTo(pts[j - 1][0], pts[j - 1][1]);
                    ctx.lineTo(pts[j][0], pts[j][1]);
                    ctx.stroke();
                }
            }
        }
        ctx.globalCompositeOperation = "source-over";
    },

    nebula(ctx, { R, P, c, t, v, gk, flash }) {
        disc(ctx, R, radial(ctx, 0, 0.15 * R, 0, 0, 0.15 * R, 1.15 * R, [[0, c(P.sapphire, P.body)], [0.55, c(P.deep, P.body)], [1, c(P.abyss, P.body)]]));
        // Mist in layers: wide cerulean, then azure and sky, then small ice wisps, each on its own
        // slow orbit so the volume turns rather than slides.
        ctx.globalCompositeOperation = "screen";
        for (const [ax, ay, wx, wy, ph, r, rgb, a] of [
            [0.45, 0.4, 0.13, 0.21, 5.3, 0.95, P.sapphire, 0.6],
            [0.38, 0.28, 0.23, 0.31, 0, 0.8, CER, 0.62],
            [0.32, 0.36, 0.17, 0.27, 2.1, 0.62, AZURE, 0.55],
            [0.42, 0.22, 0.29, 0.19, 4, 0.48, SKY, 0.48],
            [0.26, 0.34, 0.37, 0.23, 1.2, 0.34, ICE, 0.46],
            [0.5, 0.3, 0.21, 0.33, 3.1, 0.26, ICE, 0.38],
        ]) {
            const x = ax * R * Math.sin(t * wx + ph), y = ay * R * Math.cos(t * wy + ph * 1.3) + 0.05 * R, rr = r * R * (1 + 0.12 * v);
            const k = a * (0.45 + 0.55 * gk);
            ctx.fillStyle = radial(ctx, x, y, 0, x, y, rr, [[0, c(rgb, k)], [0.45, c(rgb, k * 0.4)], [1, c(rgb, 0)]]);
            ctx.fillRect(-R, -R, 2 * R, 2 * R);
        }
        // Two dust lanes crossing: velvet needs shadow to read as depth.
        ctx.globalCompositeOperation = "source-over";
        for (const [dx, dy, rot, sy, a] of [[0.12, 0.1, -0.35, 0.28, 0.5], [-0.18, -0.22, 0.5, 0.18, 0.32]]) {
            ctx.save();
            ctx.translate(dx * R * Math.sin(t * 0.2 + rot), dy * R);
            ctx.rotate(rot + 0.12 * Math.sin(t * 0.15));
            ctx.scale(1, sy);
            disc(ctx, R, radial(ctx, 0, 0, 0, 0, 0, R, [[0, c(P.abyss, a)], [1, c(P.abyss, 0)]]));
            ctx.restore();
        }
        ctx.globalCompositeOperation = "lighter";
        const cx = 0.08 * R * Math.sin(t * 0.5), cy = 0.06 * R + 0.05 * R * Math.cos(t * 0.7), cr = 0.46 * R * (1 + 0.18 * v + 0.12 * flash);
        ctx.fillStyle = radial(ctx, cx, cy, 0, cx, cy, cr, [[0, c(WHITE, 0.14 + 0.5 * gk)], [0.22, c(ICE, 0.42 * gk)], [0.6, c(AZURE, 0.14 * gk)], [1, c(AZURE, 0)]]);
        ctx.fillRect(-R, -R, 2 * R, 2 * R);
        // Motes only where there are pixels for them: at 40pt they would read as noise.
        const show = Math.min(1, Math.max(0, (R - 24) / 30));
        for (let i = 0; show && i < 10; i++) {
            const a = i * 2.399 + t * 0.04, d = 0.8 * R * Math.sqrt((i + 0.5) / 10);
            ctx.fillStyle = c(i % 3 ? ICE : WHITE, show * gk * (0.12 + 0.3 * (0.5 + 0.5 * Math.sin(t * 1.3 + i * 1.9))));
            ctx.beginPath();
            ctx.arc(d * Math.cos(a), d * Math.sin(a) * 0.9, 0.016 * R, 0, TAU);
            ctx.fill();
        }
        ctx.globalCompositeOperation = "source-over";
    },

    horizon(ctx, { R, P, c, t, e, v, gk }) {
        ctx.fillStyle = linear(ctx, 0, -R, 0, R, [[0, c(P.deep, 0.78)], [0.5, c(P.abyss, 0.86)], [1, c(P.deep, 0.92)]]);
        ctx.fillRect(-R, -R, 2 * R, 2 * R);
        const hy = 0.06 * R + 0.02 * R * Math.sin(t * 0.4);
        ctx.globalCompositeOperation = "lighter";
        ctx.fillStyle = linear(ctx, 0, hy, 0, -R, [[0, c(AZURE, 0.42 * gk)], [0.35, c(CER, 0.14 * gk)], [1, c(CER, 0)]]);
        ctx.fillRect(-R, -R, 2 * R, R + hy);
        ctx.fillStyle = linear(ctx, 0, hy, 0, R, [[0, c(SKY, 0.26 * gk)], [0.5, c(CER, 0.06 * gk)], [1, c(CER, 0)]]);
        ctx.fillRect(-R, hy, 2 * R, R - hy);
        ctx.save();
        ctx.translate(0, hy);
        ctx.scale(1.9, 0.5);
        disc(ctx, 0.42 * R, radial(ctx, 0, 0, 0, 0, 0, 0.42 * R, [[0, c(ICE, 0.55 * gk)], [0.4, c(AZURE, 0.22 * gk)], [1, c(AZURE, 0)]]));
        ctx.restore();
        // The horizon bows as a sphere bends it; listening turns it into the voice.
        ctx.beginPath();
        for (let x = -R; x <= R + 0.01; x += R / 40) {
            const u = x / R, env = Math.cos(u * Math.PI / 2) ** 2;
            ctx.lineTo(x, hy + 0.08 * R * u * u
                + v * env * R * (0.16 * Math.sin(u * 8 + t * 6.5) + 0.07 * Math.sin(u * 15 - t * 9.7 + 1))
                + 0.014 * R * e * Math.sin(u * 6 + t * 1.5));
        }
        ctx.lineCap = "round";
        for (const [w, rgb, a] of [[0.2 * R, AZURE, 0.1 * gk], [0.08 * R, SKY, 0.28 * gk], [Math.max(0.8, 0.024 * R), WHITE, 0.5 + 0.4 * gk]]) {
            ctx.lineWidth = w;
            ctx.strokeStyle = c(rgb, a);
            ctx.stroke();
        }
        ctx.globalCompositeOperation = "source-over";
        // Thick glass: a second, inner rim the lens is ground to.
        ctx.lineWidth = 0.035 * R;
        ctx.strokeStyle = c(WHITE, 0.07);
        ctx.beginPath();
        ctx.arc(0, 0, 0.8 * R, 0, TAU);
        ctx.stroke();
    },

    drop(ctx, { R, P, c, t, e, v, gk, flash, k }) {
        disc(ctx, R, radial(ctx, 0, -0.2 * R, 0, 0, -0.2 * R, 1.15 * R, [[0, c(P.deep, 0.82)], [1, c(P.abyss, 0.95)]]));
        const cx = 0.03 * R * Math.sin(t * 0.6), cy = 0.14 * R + 0.035 * R * Math.sin(t * 0.9), rb = 0.44 * R * (1 + 0.1 * v + 0.06 * flash);
        ctx.globalCompositeOperation = "lighter";
        ctx.fillStyle = radial(ctx, cx, cy, 0, cx, cy, 0.95 * R, [[0, c(AZURE, 0.3 * gk)], [1, c(AZURE, 0)]]);
        ctx.fillRect(-R, -R, 2 * R, 2 * R);
        ctx.globalCompositeOperation = "source-over";
        const A = 0.5 + 0.7 * e, N = 40, pts = [];
        for (let j = 0; j < N; j++) {
            const a = (j / N) * TAU;
            const r = rb * (1 + A * (0.07 * Math.sin(3 * a + t * 1.2) + 0.05 * Math.sin(5 * a - t * 1.7 + 1) + 0.035 * Math.sin(2 * a + t * 0.8 + 2.4)) + 0.05 * v * Math.sin(4 * a + t * 5));
            pts.push([cx + r * Math.cos(a), cy + r * Math.sin(a)]);
        }
        const mid = (p, q) => [(p[0] + q[0]) / 2, (p[1] + q[1]) / 2];
        ctx.beginPath();
        ctx.moveTo(...mid(pts[N - 1], pts[0]));
        for (let j = 0; j < N; j++) ctx.quadraticCurveTo(...pts[j], ...mid(pts[j], pts[(j + 1) % N]));
        ctx.closePath();
        ctx.save();
        ctx.shadowBlur = 0.45 * R * k;
        ctx.shadowColor = c(AZURE, 0.6 * gk);
        ctx.fillStyle = radial(ctx, cx - 0.16 * R, cy - 0.18 * R, 0, cx, cy, rb * 1.15, [[0, c(ICE, 1)], [0.3, c(SKY, 1)], [0.68, c(CER, 1)], [1, c(P.sapphire, 1)]]);
        ctx.globalAlpha = 0.7 + 0.3 * Math.min(1, gk);
        ctx.fill();
        ctx.restore();
        ctx.globalCompositeOperation = "lighter";
        const nx = cx - 0.05 * R, ny = cy - 0.06 * R;
        ctx.fillStyle = radial(ctx, nx, ny, 0, nx, ny, 0.22 * R * (1 + 0.3 * v), [[0, c(WHITE, 0.5 * gk)], [1, c(WHITE, 0)]]);
        ctx.fillRect(-R, -R, 2 * R, 2 * R);
        ctx.globalCompositeOperation = "source-over";
        // The meniscus: a thin catch-light along the drop's upper left.
        ctx.lineWidth = Math.max(0.6, 0.03 * R);
        ctx.lineCap = "round";
        ctx.strokeStyle = c(WHITE, 0.38);
        ctx.beginPath();
        ctx.arc(cx, cy, rb * 0.8, 3.6, 4.75);
        ctx.stroke();
        const show = Math.min(1, Math.max(0, (R - 24) / 30));
        for (let i = 0; show && i < 3; i++) {
            const p = (t * 0.12 + i / 3) % 1;
            ctx.strokeStyle = c(ICE, show * (1 - p) * 0.55 * (0.3 + 0.7 * e));
            ctx.lineWidth = Math.max(0.5, 0.012 * R);
            ctx.beginPath();
            ctx.arc(0.25 * R * Math.sin(i * 2.1 + p * 3), cy - rb * 0.7 - p * 0.75 * R, 0.035 * R * (1 - 0.4 * p), 0, TAU);
            ctx.stroke();
        }
    },
};

// The glass every direction shares, then the state cue, then the rim outside the clip.
function draw(o, dir, light) {
    const { ctx, S, W, w } = o;
    const R = S / 2, P = light ? LIGHT : DARK, still = reduced();
    const sat = 1 - w.paused;
    const c = (rgb, a) => {
        const g = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
        return `rgb(${rgb.map(x => Math.round(g + (x - g) * sat)).join(" ")} / ${Math.max(0, Math.min(1, a)).toFixed(3)})`;
    };
    const e = STATES.reduce((s, n) => s + w[n] * ENERGY[n], 0);
    const clock = o.clock;
    const syl = 0.5 + 0.5 * Math.sin(clock * 2.9) * Math.sin(clock * 1.3 + 1);
    const v = w.listening * (still ? 0.6 : 0.35 + 0.65 * syl * (0.6 + 0.4 * Math.sin(clock * 13)));
    const p = (clock % 3.6) / 3.6;
    const flash = still ? 0 : w.capturing * Math.exp(-(((p - 0.15) / 0.05) ** 2));
    const gk = 0.25 + 0.75 * e + 0.5 * flash + 0.25 * v;
    const f = { R, P, c, t: o.t, e, v, gk, flash, k: o.k };

    ctx.setTransform(o.k, 0, 0, o.k, (W * o.k) / 2, (W * o.k) / 2);
    ctx.clearRect(-W / 2, -W / 2, W, W);

    const halo = P.halo * (w.listening * (0.8 + 0.3 * v) + w.writing * 0.4 + w.capturing * 0.28 + flash * 0.5);
    if (halo > 0.01) {
        ctx.fillStyle = radial(ctx, 0, 0, 0.85 * R, 0, 0, 1.75 * R, [[0, c(AZURE, 0.5 * halo)], [0.4, c(CER, 0.18 * halo)], [1, c(CER, 0)]]);
        ctx.fillRect(-W / 2, -W / 2, W, W);
    }

    ctx.save();
    ctx.beginPath();
    ctx.arc(0, 0, R, 0, TAU);
    ctx.clip();
    INTERIORS[dir](ctx, f);
    disc(ctx, R, radial(ctx, 0, 0, 0.5 * R, 0, 0, R, [[0, c(P.abyss, 0)], [0.72, c(P.abyss, light ? 0.12 : 0.22)], [1, c(P.abyss, light ? 0.4 : 0.66)]]));
    ctx.save();
    ctx.translate(0.06 * R, 0.7 * R);
    ctx.scale(1, 0.5);
    disc(ctx, 0.62 * R, radial(ctx, 0, 0, 0, 0, 0, 0.62 * R, [[0, c(SKY, 0.32 * (0.4 + 0.6 * Math.min(1, gk)))], [1, c(SKY, 0)]]));
    ctx.restore();
    ctx.save();
    ctx.translate(-0.34 * R, -0.46 * R);
    ctx.rotate(-0.55);
    ctx.scale(1, 0.58);
    disc(ctx, 0.38 * R, radial(ctx, 0, 0, 0, 0, 0, 0.38 * R, [[0, `rgb(255 255 255 / ${P.spec})`], [0.5, `rgb(255 255 255 / ${P.spec * 0.22})`], [1, "rgb(255 255 255 / 0)"]]));
    ctx.restore();
    ctx.fillStyle = radial(ctx, -0.44 * R, -0.5 * R, 0, -0.44 * R, -0.5 * R, 0.07 * R, [[0, "rgb(255 255 255 / 0.95)"], [1, "rgb(255 255 255 / 0)"]]);
    ctx.fillRect(-R, -R, 2 * R, 2 * R);
    ctx.lineWidth = 0.05 * R;
    ctx.lineCap = "round";
    ctx.strokeStyle = `rgb(255 255 255 / ${light ? 0.3 : 0.16})`;
    ctx.beginPath();
    ctx.arc(0, 0, 0.88 * R, 3.55, 4.4);
    ctx.stroke();

    // Capturing: once per appshot the ring closes on the core like an iris.
    if (w.capturing > 0.01) {
        const s = still ? 1 : p < 0.16 ? 1.6 - (0.7 * p) / 0.16 : p < 0.26 ? 0.9 + (0.1 * (p - 0.16)) / 0.1 : 1;
        const a = w.capturing * (still ? 1 : Math.min(1, p / 0.08));
        const lw = Math.max(1, 0.022 * R);
        ctx.lineWidth = lw * 3;
        ctx.strokeStyle = c(AZURE, 0.16 * a);
        ctx.beginPath();
        ctx.arc(0, 0, 0.62 * R * s, 0, TAU);
        ctx.stroke();
        ctx.lineWidth = lw;
        ctx.strokeStyle = c(ICE, 0.85 * a);
        ctx.stroke();
    }
    // Writing: a short arc runs round, brightest at its head.
    if (w.writing > 0.01) {
        const head = still ? -Math.PI / 4 : (clock / 1.4) * TAU, span = 1.3, n = 12;
        ctx.lineWidth = Math.max(1.1, 0.026 * R);
        ctx.lineCap = "butt";
        for (let i = 0; i < n; i++) {
            ctx.strokeStyle = c(ICE, w.writing * ((i + 1) / n) ** 1.5);
            ctx.beginPath();
            ctx.arc(0, 0, 0.62 * R, head - span + (i * span) / n, head - span + ((i + 1) * span) / n + 0.01);
            ctx.stroke();
        }
        ctx.fillStyle = c(WHITE, w.writing);
        ctx.beginPath();
        ctx.arc(0.62 * R * Math.cos(head), 0.62 * R * Math.sin(head), ctx.lineWidth * 0.62, 0, TAU);
        ctx.fill();
    }
    // Paused: two grey bars, and nothing blue.
    if (w.paused > 0.01) {
        const s = 0.6 + 0.4 * w.paused, bw = 0.12 * R * s, bh = 0.5 * R * s, gap = 0.16 * R * s;
        ctx.fillStyle = `rgb(${light ? "246 247 249" : "214 219 226"} / ${w.paused})`;
        for (const x of [-gap / 2 - bw, gap / 2]) {
            ctx.beginPath();
            ctx.roundRect(x, -bh / 2, bw, bh, bw / 2.5);
            ctx.fill();
        }
    }
    ctx.restore();

    ctx.lineWidth = 1;
    ctx.strokeStyle = linear(ctx, 0, -R, 0, R, [[0, `rgb(255 255 255 / ${light ? 0.85 : 0.42})`], [0.5, c(SKY, light ? 0.3 : 0.1)], [1, c(ICE, light ? 0.6 : 0.32)]]);
    ctx.beginPath();
    ctx.arc(0, 0, R - 0.5, 0, TAU);
    ctx.stroke();
}

const orbs = new Set();
const seen = new IntersectionObserver(entries => {
    for (const en of entries) en.target.orb.visible = en.isIntersecting;
});
let raf = 0, last = 0;

function frame(now) {
    const dt = last ? Math.min(0.05, (now - last) / 1000) : 0;
    last = now;
    const light = document.documentElement.dataset.theme === "light", still = reduced();
    for (const o of orbs) {
        if (!o.cv.isConnected) {
            orbs.delete(o);
            seen.unobserve(o.cv);
            continue;
        }
        if (!o.visible) continue;
        const s = o.cv.closest("[data-ob]")?.dataset.ob ?? "capturing";
        const dir = o.cv.closest("[data-orb]")?.dataset.orb ?? LEAD;
        const key = `${s} ${dir} ${light} ${still}`;
        if (still && key === o.key) continue;
        o.key = key;
        const k = still ? 1 : 1 - Math.exp(-dt * 7);
        for (const n of STATES) o.w[n] += (+(n === s) - o.w[n]) * k;
        if (!still) {
            o.t += dt * STATES.reduce((sum, n) => sum + o.w[n] * ENERGY[n], 0);
            o.clock += dt;
        }
        draw(o, dir, light);
    }
    raf = orbs.size ? requestAnimationFrame(frame) : 0;
    if (!raf) last = 0;
}

// Lights every orb canvas under root. Call after root is in the document, so the orb has a size.
export function lightOrbs(root) {
    for (const cv of root.querySelectorAll("canvas.orb-gl")) {
        if (cv.orb) continue;
        const S =cv.parentElement.offsetWidth || 40, W = Math.round(S * 1.8);
        const k = (devicePixelRatio || 1) * (S < 64 ? 2 : 1);
        Object.assign(cv.style, { width: `${W}px`, height: `${W}px` });
        cv.width = cv.height = Math.round(W * k);
        const s = cv.closest("[data-ob]")?.dataset.ob ?? "capturing";
        const o = { cv, ctx: cv.getContext("2d"), S, W, k, visible: true, key: "", clock: 0,
            t: SEED[cv.closest("[data-orb]")?.dataset.orb ?? LEAD], w: Object.fromEntries(STATES.map(n => [n, +(n === s)])) };
        cv.orb = o;
        orbs.add(o);
        seen.observe(cv);
    }
    if (!raf && orbs.size) raf = requestAnimationFrame(frame);
}
