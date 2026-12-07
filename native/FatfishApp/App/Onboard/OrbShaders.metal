#include <metal_stdlib>
#include <SwiftUI/SwiftUI_Metal.h>
using namespace metal;

// The orb's Metal cores, drawn with SwiftUI's .colorEffect over the orb's frame (DreamyOrb.swift).
// Every core takes the same arguments:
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

// What sets the three calibrations apart.
struct Look {
    float rim;     // points left clear around the sphere, for the glass to show
    float soft;    // 0 crisp cloud edges, 1 haze
    float pace;    // drift speed
    float pastel;  // how far every colour lifts toward cloud white
};

// A sunlit sphere of sky with white cloud drifting through it. No weight scales time, so a state
// change never makes the clouds jump.
half4 sky(float2 position, float2 size, float time, float4 w, float3 D, float3 C, float3 G, float3 M, Look look) {
    float2 delta = position - size * 0.5;
    float halfExtent = size.x * 0.5;
    float distFromCenter = length(delta);
    if (distFromCenter > halfExtent) return half4(0.0);
    float radius = halfExtent - look.rim;
    float2 uv = delta / radius;  // -1...1 across the sphere, y down
    float r = length(uv);
    float z = sqrt(saturate(1.0 - r * r));  // the sphere's height under this point
    float t = time * look.pace;
    float breath = 0.5 + 0.5 * sin(time * 1.4);

    // A ball, not a disc: the middle magnified, the limb crowded. The sky turns slowly; writing
    // curls the middle back and forth.
    float2 p = uv * mix(1.12, 0.88, z);
    p = rotation(t * 0.05 + w.z * 0.7 * (1.0 - r) * sin(time * 0.8)) * p;
    float2 q = p * 2.3 + float2(t * 0.04, -t * 0.025);
    float2 warp = float2(fbm(q + float2(0.0, t * 0.06)), fbm(q + float2(5.2, 1.3) - t * 0.05));
    warp += w.z * 0.3 * float2(sin(time * 0.9 + q.y * 1.7), cos(time * 0.7 + q.x * 1.9));
    float n = fbm(q + 1.6 * warp) - 0.06 * uv.y;  // more cloud toward the sunlit top

    float from = mix(0.4, 0.35, w.y);  // listening gathers more cloud
    float cloud = smoothstep(from, from + mix(0.24, 0.32, look.soft), n);

    float3 col = mix(mix(G, M, 0.3), mix(D, C, 0.35), smoothstep(-0.9, 1.0, uv.y + 0.3 * (warp.x - 0.5)));
    col = mix(col, D, 0.3 * w.z);  // writing: a deeper azure
    float3 white = mix(mix(M, C, 0.4), M, saturate(cloud * 1.3 - uv.y * 0.4));  // a blue underside, white tops
    col = mix(col, white, cloud * mix(0.95, 0.85, look.soft));

    // Lit from the upper left: haze on the lit limb, deeper azure on the far one.
    float limb = pow(1.0 - z, 2.5);
    float lit = 0.5 - 0.5 * dot(uv / max(r, 1e-3), float2(0.6, 0.8));
    col = mix(col, D, 0.3 * limb * (1.0 - lit));
    col = mix(col, M, 0.4 * limb * lit);
    col = mix(col, M, w.y * (0.1 + 0.08 * breath) * exp(-r * r * 2.0));  // listening: the middle brightens with each breath
    float2 s = (uv - float2(-0.38, -0.45)) * float2(1.0, 1.4);
    col += 0.1 * exp(-dot(s, s) * 5.0);  // a broad soft sheen
    col = mix(col, M, look.pastel);

    // Paused: the same clouds in pale grey.
    float grey = dot(col, float3(0.299, 0.587, 0.114));
    col = mix(col, float3(0.78, 0.79, 0.80) * (0.7 + 0.35 * grey), w.w);

    float a = smoothstep(1.0, 1.0 - 1.0 / radius, r);
    // Where a look leaves a rim, a little light on the glass's edge, brightest toward the light.
    float frame = smoothstep(halfExtent, halfExtent - 1.0, distFromCenter);
    float rim = (frame - a) * (0.08 + 0.42 * lit * lit);
    return half4(half3(saturate(col) * a + M * rim), half(a + rim));
}

}  // namespace orb

// 1. Bright sky and crisp white cloud, filling the sphere to its edge.
[[ stitchable ]] half4 skyCloud(float2 position, half4 color, float2 size, float time, float4 w,
                                half4 deep, half4 core, half4 glow, half4 mist) {
    return orb::sky(position, size, time, w, float3(deep.rgb), float3(core.rgb), float3(glow.rgb), float3(mist.rgb),
                    orb::Look{0.0, 0.0, 1.0, 0.0});
}

// 2. The same sky, with a hairline of the clear glass behind it left showing at the edge.
[[ stitchable ]] half4 glassCloud(float2 position, half4 color, float2 size, float time, float4 w,
                                  half4 deep, half4 core, half4 glow, half4 mist) {
    return orb::sky(position, size, time, w, float3(deep.rgb), float3(core.rgb), float3(glow.rgb), float3(mist.rgb),
                    orb::Look{max(1.5, size.x * 0.012), 0.0, 1.0, 0.0});
}

// 3. Paler and softer, drifting at half the pace.
[[ stitchable ]] half4 softMist(float2 position, half4 color, float2 size, float time, float4 w,
                                half4 deep, half4 core, half4 glow, half4 mist) {
    return orb::sky(position, size, time, w, float3(deep.rgb), float3(core.rgb), float3(glow.rgb), float3(mist.rgb),
                    orb::Look{0.0, 1.0, 0.5, 0.2});
}

// The display's edge while capture runs: EdgeGlow.profile (FatfishCore), sampled by the distance in
// from the display's edge (EdgeGlow.inset), so nothing past its last sample is touched. Each corner
// is an arc of its own radius in `radii` (top left, top right, bottom left, bottom right; 0 square).
// A slow swell travels round the perimeter and only ever dims it. SwiftUI's opacity sets how strong it is.
[[ stitchable ]] half4 dreamyEdgeHue(float2 position, half4 color, float2 size, float4 radii, float time,
                                     device const float *profile, int count, float resolution,
                                     half4 line, half4 bloom) {
    float2 right = step(size * 0.5, position);
    float r = mix(mix(radii.x, radii.y, right.x), mix(radii.z, radii.w, right.x), right.y);
    float2 q = r - min(position, size - position);
    float inset = r - length(max(q, 0.0)) - min(max(q.x, q.y), 0.0);
    if (count < 2 || inset <= -0.5) return half4(0.0);
    float i = max(inset, 0.0) * resolution;
    if (i >= float(count - 1)) return half4(0.0);
    int k = int(i);
    // Full strength up to the edge, then gone half a point past it: the display's own mask cuts the
    // corner's arc, and the hairline never thins or steps inside it.
    float alpha = mix(profile[k], profile[k + 1], fract(i)) * saturate(1.0 + 2.0 * inset);
    float2 around = normalize(position - size * 0.5 + 0.001);
    alpha *= 0.8 + 0.2 * orb::fbm(around * 1.6 + float2(time * 0.06, -time * 0.045));
    float3 col = mix(float3(line.rgb), float3(bloom.rgb), smoothstep(1.0, 4.0, inset));
    return half4(half3(col * alpha), half(alpha));
}
