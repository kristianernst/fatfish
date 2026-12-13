#include <metal_stdlib>
#include <SwiftUI/SwiftUI_Metal.h>
using namespace metal;

// The orb's Metal core, drawn with SwiftUI's .colorEffect over the orb's frame (DreamyOrb.swift).
// Arguments:
//   size        the orb's frame in points
//   time        seconds; pinned for a still frame
//   w           state weights (capturing, listening, writing, paused), blended while a state changes
//   deep...mist OrbPalette.dreamyBlue: azure, sky, bright sky, cloud
// Output is premultiplied and clear outside the sphere.

namespace orb {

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

float2x2 rotation(float a) {
    float c = cos(a), s = sin(a);
    return float2x2(c, s, -s, c);
}

}  // namespace orb

// Bright sky and crisp white cloud drifting across a sunlit sphere. No weight scales time, so a
// state change never makes the clouds jump.
[[ stitchable ]] half4 skyCloud(float2 position, half4 color, float2 size, float time, float4 w,
                                half4 deep, half4 core, half4 glow, half4 mist) {
    float3 D = float3(deep.rgb), C = float3(core.rgb), G = float3(glow.rgb), M = float3(mist.rgb);
    float2 delta = position - size * 0.5;
    float radius = size.x * 0.5;
    if (length(delta) > radius) return half4(0.0);
    float2 uv = delta / radius;  // -1...1 across the sphere, y down
    float r = length(uv);
    float z = sqrt(saturate(1.0 - r * r));  // the sphere's height under this point
    float breath = 0.5 + 0.5 * sin(time * 1.4);

    // A ball, not a disc: the middle magnified, the limb crowded. The sky turns slowly; writing
    // curls the middle back and forth.
    float2 p = uv * mix(1.12, 0.88, z);
    p = orb::rotation(time * 0.05 + w.z * 0.7 * (1.0 - r) * sin(time * 0.8)) * p;
    float2 q = p * 2.3 + float2(time * 0.04, -time * 0.025);
    float2 warp = float2(orb::fbm(q + float2(0.0, time * 0.06)), orb::fbm(q + float2(5.2, 1.3) - time * 0.05));
    warp += w.z * 0.3 * float2(sin(time * 0.9 + q.y * 1.7), cos(time * 0.7 + q.x * 1.9));
    float n = orb::fbm(q + 1.6 * warp) - 0.06 * uv.y;  // more cloud toward the sunlit top

    float from = mix(0.4, 0.35, w.y);  // listening gathers more cloud
    float cloud = smoothstep(from, from + 0.24, n);

    float3 col = mix(mix(G, M, 0.3), mix(D, C, 0.35), smoothstep(-0.9, 1.0, uv.y + 0.3 * (warp.x - 0.5)));
    col = mix(col, D, 0.3 * w.z);  // writing: a deeper azure
    float3 white = mix(mix(M, C, 0.4), M, saturate(cloud * 1.3 - uv.y * 0.4));  // a blue underside, white tops
    col = mix(col, white, cloud * 0.95);

    // Lit from the upper left: haze on the lit limb, deeper azure on the far one.
    float limb = pow(1.0 - z, 2.5);
    float lit = 0.5 - 0.5 * dot(uv / max(r, 1e-3), float2(0.6, 0.8));
    col = mix(col, D, 0.3 * limb * (1.0 - lit));
    col = mix(col, M, 0.4 * limb * lit);
    // A quiet azure rim, firmer on the far limb, so the ball keeps its edge on a white page. About
    // two and a half points wide, and never more than an eighth of a small orb.
    float rim = smoothstep(1.0 - min(2.5 / radius, 0.12), 1.0, r);
    col = mix(col, D, rim * (0.12 + 0.22 * (1.0 - lit)));
    col = mix(col, M, w.y * (0.1 + 0.08 * breath) * exp(-r * r * 2.0));  // listening: the middle brightens with each breath
    float2 s = (uv - float2(-0.38, -0.45)) * float2(1.0, 1.4);
    col += 0.1 * exp(-dot(s, s) * 5.0);  // a broad soft sheen

    // Paused: the same clouds in pale grey.
    float grey = dot(col, float3(0.299, 0.587, 0.114));
    col = mix(col, float3(0.78, 0.79, 0.80) * (0.7 + 0.35 * grey), w.w);

    float a = smoothstep(1.0, 1.0 - 1.0 / radius, r);
    return half4(half3(saturate(col) * a), half(a));
}

// The display's edge while capture runs: a profile (EdgeGlow.haze, DreamyOrb.swift) sampled by the
// distance in from the display's edge (EdgeGlow.inset), so nothing past its last sample is touched.
// Each corner is an arc of its own radius in `radii` (top left, top right, bottom left, bottom right;
// 0 square). A slow swell travels round the perimeter; where it ebbs, the light draws back toward
// the edge and dims a little, so it only ever recedes. SwiftUI's opacity sets how strong it is.
[[ stitchable ]] half4 dreamyEdgeHue(float2 position, half4 color, float2 size, float4 radii, float time,
                                     device const float *profile, int count, float resolution,
                                     half4 line, half4 bloom, float2 origin) {
    float2 pos = position + origin;
    float2 right = step(size * 0.5, pos);
    float r = mix(mix(radii.x, radii.y, right.x), mix(radii.z, radii.w, right.x), right.y);
    float2 q = r - min(pos, size - pos);
    float inset = r - length(max(q, 0.0)) - min(max(q.x, q.y), 0.0);
    if (count < 2 || inset <= -0.5) return half4(0.0);
    // The swell only draws the light in, so past the profile without it is past it with it.
    if (max(inset, 0.0) * resolution >= float(count - 1)) return half4(0.0);
    float2 around = normalize(pos - size * 0.5 + 0.001);
    float swell = orb::fbm(around * 1.6 + float2(time * 0.06, -time * 0.045));
    float i = max(inset, 0.0) * resolution * (1.0 + 0.3 * saturate(1.0 - swell));
    if (i >= float(count - 1)) return half4(0.0);
    int k = int(i);
    // Full strength up to the edge, then gone half a point past it: the display's own mask cuts the
    // corner's arc, and the light never thins or steps inside it.
    float alpha = mix(profile[k], profile[k + 1], fract(i)) * saturate(1.0 + 2.0 * inset);
    alpha *= 0.85 + 0.15 * swell;
    float3 col = mix(float3(line.rgb), float3(bloom.rgb), smoothstep(0.5, 6.0, inset));
    return half4(half3(col * alpha), half(alpha));
}
