#include <metal_stdlib>
#include <SwiftUI/SwiftUI_Metal.h>
using namespace metal;

// The orb's Metal cores, drawn with SwiftUI's .colorEffect inside a Liquid Glass circle (DreamyOrb.swift).
// Every core takes the same arguments:
//   size        the orb's frame in points
//   time        seconds; pinned for a still frame
//   w           state weights (listening, capturing, writing, paused), blended while a state changes
//   deep...mist OrbPalette.dreamyBlue, dark to pale
// Output is premultiplied and clear outside the circle. The core fills the inner CORE of the orb's
// radius; the ring outside it is left to the Liquid Glass, with only a spill of light and an ice rim.
// uv runs -1...1 across the core, y down.

namespace orb {

constant float CORE = 0.9;

float hash(float2 p) {
    p = fract(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return fract(p.x * p.y);
}

float noise(float2 p) {
    float2 i = floor(p), f = fract(p);
    float2 u = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + float2(1, 0)), u.x), mix(hash(i + float2(0, 1)), hash(i + float2(1, 1)), u.x), u.y);
}

float fbm(float2 p) {
    const float2x2 turn = float2x2(0.8, 0.6, -0.6, 0.8);
    float value = 0.0, amplitude = 0.5;
    for (int i = 0; i < 5; i++) {
        value += amplitude * noise(p);
        p = turn * p * 2.03 + 11.7;
        amplitude *= 0.5;
    }
    return value;
}

float gauss(float x, float width) { return exp(-(x * x) / (width * width)); }

struct Lens {
    float2 uv;
    float r;
    // Height of the sphere under this point: 1 at the centre, 0 at the rim.
    float z;
    // Where the ray through this point lands inside the ball: the centre magnified, the rim crowded.
    float2 inner;
};

Lens lens(float2 position, float2 size) {
    Lens l;
    l.uv = (position - size * 0.5) / (size.x * 0.5 * CORE);
    l.r = length(l.uv);
    l.z = sqrt(saturate(1.0 - l.r * l.r));
    l.inner = l.uv * mix(1.45, 0.72, l.z);
    return l;
}

// The four states, laid over any core.
float3 states(Lens l, float t, float4 w, float3 col, float3 glow, float3 mist) {
    // Listening: a wide luminous core, and a soft bloom breathing around it.
    float breath = 0.5 + 0.5 * sin(t * 1.3);
    col += glow * w.x * (0.24 + 0.06 * breath) * exp(-l.r * l.r * 3.0);
    col += glow * w.x * 0.1 * gauss(l.r - (0.6 + 0.06 * breath), 0.16);

    // Capturing: an iris ring closing gently around a tighter core.
    float iris = 0.56 + 0.035 * sin(t * 1.6);
    col *= 1.0 - w.y * 0.5 * smoothstep(iris + 0.01, iris + 0.14, l.r);
    col = mix(col, mist, w.y * 0.92 * gauss(l.r - iris, 0.017));
    col += glow * w.y * 0.25 * gauss(l.r - iris, 0.06);

    // Writing: the light gathers to a point while an arc traces the inner rim.
    col = mix(col, col * 0.55, w.z * smoothstep(0.1, 0.6, l.r));
    col += mist * w.z * 0.8 * exp(-l.r * l.r * 20.0);
    float behind = fmod(t * 1.25 - atan2(l.uv.y, l.uv.x) + 12.566, 6.2832);  // radians since the arc's head passed
    col += mist * w.z * 2.0 * gauss(l.r - 0.79, 0.026) * exp(-behind * 1.0) * step(behind, 4.2);
    return col;
}

// Paused frost, limb and rim light, specular, then the glass ring: a spill of the core's light and
// an ice rim over the native Liquid Glass.
half4 finish(Lens l, float t, float4 w, float3 col, float3 glow, float3 mist, float2 size) {
    float lit = 1.0 - w.w;
    float grey = dot(col, float3(0.299, 0.587, 0.114));
    col = mix(col, float3(0.70, 0.715, 0.73) * (0.6 + 0.5 * grey), w.w);

    // Light falls off toward the limb, and the rim catches it from the lower right: a lit ball.
    col *= 1.0 - 0.5 * smoothstep(0.45, 1.0, l.r);
    float side = 0.55 + 0.45 * dot(l.uv / max(l.r, 1e-3), float2(0.55, 0.83));
    float pulse = 1.0 + w.y * 0.4 * sin(t * 1.6);
    col += mix(float3(0.9), mix(glow, mist, 0.5), lit) * pow(1.0 - l.z, 4.0) * 0.55 * side * pulse;
    col += glow * lit * 0.22 * gauss(l.r - 0.86, 0.07) * smoothstep(0.1, 0.8, l.uv.y);
    // A window light and its sharp core, top left.
    float2 s = (l.uv - float2(-0.36, -0.48)) * float2(1.0, 1.8);
    col += 0.16 * exp(-dot(s, s) * 8.0) + 0.7 * exp(-dot(s, s) * 150.0);
    col = saturate(col);

    float edge = 2.5 / (size.x * CORE);
    float core = smoothstep(1.0, 1.0 - edge, l.r) * mix(0.97, 0.5, w.w);
    float outer = smoothstep(1.0 / CORE, 1.0 / CORE - edge, l.r);
    float spill = lit * 0.22 * exp(-max(l.r - 1.0, 0.0) * 22.0);
    float rim = 0.14 * gauss(l.r - (1.0 / CORE - 0.025), 0.02);
    float glass = (spill + rim) * (1.0 - core) * outer;
    float3 glassColor = (glow * spill + mix(float3(0.9), mist, lit) * rim) / max(spill + rim, 1e-4);
    return half4(half3(col * core + glassColor * glass), half(core + glass));
}

float caustic(float2 p, float t) {
    float2 i = p;
    float c = 1.0;
    const float intensity = 0.005;
    for (int n = 0; n < 5; n++) {
        float tt = t * (1.0 - 3.5 / float(n + 1));
        i = p + float2(cos(tt - i.x) + sin(tt + i.y), sin(tt - i.y) + cos(tt + i.x));
        c += 1.0 / length(float2(p.x / (sin(i.x + tt) / intensity), p.y / (cos(i.y + tt) / intensity)));
    }
    c = 1.17 - pow(c / 5.0, 1.4);
    return pow(abs(c), 8.0);
}

float smin(float a, float b, float k) {
    float h = saturate(0.5 + 0.5 * (b - a) / k);
    return mix(b, a, h) - k * h * (1.0 - h);
}

// Signed distance to the liquid: four drops that merge and part.
float drop(float2 p, float t) {
    float d = length(p - float2(0.16 * sin(t * 0.7), 0.1 * cos(t * 0.9))) - 0.3;
    d = smin(d, length(p - float2(0.44 * cos(t * 0.5 + 1.0), 0.3 * sin(t * 0.6 + 2.0))) - 0.16, 0.22);
    d = smin(d, length(p - float2(-0.4 * cos(t * 0.45), 0.36 * sin(t * 0.55 + 0.7))) - 0.15, 0.24);
    d = smin(d, length(p - float2(0.12 * sin(t * 0.8 + 3.0), -0.42 * cos(t * 0.4))) - 0.11, 0.2);
    return d;
}

}  // namespace orb

// 1. Domain-warped caustic filaments drifting through sapphire water.
[[ stitchable ]] half4 tidalCaustic(float2 position, half4 color, float2 size, float time, float4 w,
                                    half4 deep, half4 core, half4 glow, half4 mist) {
    float3 D = float3(deep.rgb), C = float3(core.rgb), G = float3(glow.rgb), M = float3(mist.rgb);
    orb::Lens l = orb::lens(position, size);
    float t = time * 0.2;
    float2 p = l.inner * 2.2;
    p += 0.6 * float2(orb::fbm(p * 0.7 + t * 0.5), orb::fbm(p * 0.7 - t * 0.4 + 4.1));
    float filaments = saturate(orb::caustic(p * 1.5 - 250.0, t * 1.4));

    float3 col = mix(D, C * 0.42, saturate(0.5 - l.uv.y * 0.5));
    col = mix(col, C * 0.6, 0.25 * l.z);
    col += mix(C, M, filaments) * filaments * 0.8 * (0.4 + 0.6 * l.z);
    col += G * 0.07 * orb::fbm(p * 1.2 + t);
    col = orb::states(l, time, w, col, G, M);
    return orb::finish(l, time, w, col, G, M, size);
}

// 2. Three layers of blue mist; the nearer a layer, the paler, larger and faster it drifts.
[[ stitchable ]] half4 atmosphericNebula(float2 position, half4 color, float2 size, float time, float4 w,
                                         half4 deep, half4 core, half4 glow, half4 mist) {
    float3 D = float3(deep.rgb), C = float3(core.rgb), G = float3(glow.rgb), M = float3(mist.rgb);
    orb::Lens l = orb::lens(position, size);
    float t = time * 0.05;
    float3 col = D;
    for (int k = 0; k < 3; k++) {
        float depth = float(k);
        float2 q = l.uv * mix(1.45, 0.72 - 0.08 * depth, l.z) * (1.5 + depth * 0.45);
        q += float2(t, -0.6 * t) * (1.0 + depth * 1.4) + depth * 7.31;
        float n = orb::fbm(q + 0.7 * orb::fbm(q * 1.6 - t));
        float density = smoothstep(0.36 + 0.1 * depth, 0.82, n);
        float3 tone = k == 0 ? C * 0.7 : (k == 1 ? G * 0.75 : M * 0.85);
        col = mix(col, tone, density * (0.45 + 0.12 * depth) * (0.5 + 0.5 * l.z));
    }
    col += G * 0.1 * saturate(dot(-l.uv, normalize(float2(0.5, 0.8))));
    col = orb::states(l, time, w, col, G, M);
    return orb::finish(l, time, w, col, G, M, size);
}

// 3. A glass marble holding one luminous horizon. Near the rim the line splits into sky and ice.
[[ stitchable ]] half4 acousticHorizon(float2 position, half4 color, float2 size, float time, float4 w,
                                       half4 deep, half4 core, half4 glow, half4 mist) {
    float3 D = float3(deep.rgb), C = float3(core.rgb), G = float3(glow.rgb), M = float3(mist.rgb);
    orb::Lens l = orb::lens(position, size);
    float2 q = l.inner;
    // While listening the horizon carries a faint waveform.
    float wave = w.x * 0.018 * sin(q.x * 9.0 - time * 2.4) * exp(-q.x * q.x * 1.5);
    float h = 0.1 + 0.012 * sin(time * 0.35) + wave;
    float y = q.y - h;

    float3 sky = mix(C * 0.58, D * 0.85, saturate(-y * 1.3));  // dusk, brightest at the horizon
    float3 sea = D * mix(0.7, 0.35, saturate(y * 1.4));
    float3 col = mix(sky, sea, smoothstep(-0.006, 0.006, y));
    col += M * orb::gauss(y, 0.016) * 0.9 + G * exp(-abs(y) * 7.0) * 0.26;
    col += G * 0.1 * orb::gauss(y - 0.2, 0.1) * smoothstep(0.0, 0.3, y);  // its reflection in still water

    float rim = smoothstep(0.55, 1.0, l.r);
    col += rim * (G * 0.4 * orb::gauss(q.y * 1.05 - h, 0.03) + M * 0.3 * orb::gauss(q.y * 0.95 - h, 0.025));
    col = orb::states(l, time, w, col, G, M);
    return orb::finish(l, time, w, col, G, M, size);
}

// 4. A liquid drop in clear deep water, lit from above with a pearl meniscus.
[[ stitchable ]] half4 bioluminescentDrop(float2 position, half4 color, float2 size, float time, float4 w,
                                          half4 deep, half4 core, half4 glow, half4 mist) {
    float3 D = float3(deep.rgb), C = float3(core.rgb), G = float3(glow.rgb), M = float3(mist.rgb);
    orb::Lens l = orb::lens(position, size);
    float t = time * 0.5;
    float2 p = l.inner * 0.95;
    float d = orb::drop(p, t);
    const float e = 0.01;
    float2 slope = float2(orb::drop(p + float2(e, 0), t) - d, orb::drop(p + float2(0, e), t) - d) / e;
    float inside = smoothstep(0.01, -0.01, d);
    float heart = saturate(-d * 3.2);
    float3 normal = normalize(float3(-slope * (1.0 - heart), 0.55 + heart));
    float3 light = normalize(float3(-0.4, -0.6, 0.7));
    float diffuse = saturate(dot(normal, light));
    float specular = pow(saturate(reflect(-light, normal).z), 28.0);

    float3 cobalt = mix(D, C, 0.4);
    float3 liquid = mix(cobalt, C, diffuse * 0.85) + M * specular * 0.9 + G * pow(heart, 1.5) * 0.5;
    float3 water = D * (0.6 + 0.25 * l.z) + C * 0.1 * orb::fbm(l.inner * 2.0 + t * 0.3);
    float3 col = mix(water, liquid, inside);
    col += mix(G, M, 0.6) * orb::gauss(d, 0.011) * 0.45;
    col += C * 0.3 * exp(-max(d, 0.0) * 9.0) * (1.0 - inside);
    col = orb::states(l, time, w, col, G, M);
    return orb::finish(l, time, w, col, G, M, size);
}

// The display's edge in the orb's blue, feathered inward and swelling slowly along the perimeter.
// No line is drawn at the edge itself; SwiftUI's opacity sets how strong it is.
[[ stitchable ]] half4 dreamyEdgeHue(float2 position, half4 color, float2 size, float time,
                                     half4 core, half4 glow, half4 mist) {
    const float radius = 14.0;
    float2 centre = size * 0.5;
    float2 q = abs(position - centre) - (centre - radius);
    float inset = radius - length(max(q, 0.0)) - min(max(q.x, q.y), 0.0);  // points in from the edge
    float2 around = normalize(position - centre + 0.001);
    float drift = orb::fbm(around * 1.8 + float2(time * 0.05, -time * 0.035));
    float far = exp(-inset / (75.0 * (0.6 + 0.8 * drift)));
    float near = exp(-inset / 20.0);
    float3 col = mix(float3(core.rgb), mix(float3(glow.rgb), float3(mist.rgb), 0.35), near);
    float alpha = (0.72 * far + 0.28 * near) * smoothstep(-1.0, 1.0, inset);
    return half4(half3(col * alpha), half(alpha));
}
