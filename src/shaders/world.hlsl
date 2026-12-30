
// ================================================================ World: the island grown from the listens (src/world.rs)
cbuffer View : register(b1)
{
    row_major float4x4 w_vp;
    float4 w_eye;      // w: island radius
    float4 w_right;    float4 w_up;   float4 w_fwd;
    float4 w_sun;      // w: daylight
    float4 w_moon;     // w: plant of the artist playing
    float4 w_misc;     // x: dusk
};

float3 horizon(float3 d)
{
    float day = w_sun.w;
    float3 c = lerp(float3(0.085, 0.125, 0.240), float3(0.60, 0.74, 0.86), day);
    c *= lerp(1.0, 0.25 + 0.75 * day, extra.w);
    float side = 0.35 + 0.65 * saturate(dot(normalize(d.xz + 1e-4), normalize(w_sun.xz + 1e-4)) * 0.5 + 0.5);
    c = lerp(c, float3(0.98, 0.46, 0.22), w_misc.x * 0.8 * side);
    // the music tints the air
    return lerp(c, c_accent.rgb * lerp(0.45 - 0.35 * extra.w, 0.95, day), 0.22 + 0.10 * bass_s);
}

float3 sky(float3 d, bool detail)
{
    float day = w_sun.w, night = 1.0 - day;
    float3 zen = lerp(float3(0.016, 0.026, 0.075), float3(0.15, 0.34, 0.66), day);
    zen *= lerp(1.0, day, extra.w);      // OLED: the night sky is really black
    zen = lerp(zen, float3(0.26, 0.20, 0.42), w_misc.x * 0.6);
    float t = saturate(d.y);
    float3 col = lerp(horizon(d), zen, pow(t, 0.5));
    float s = saturate(dot(d, w_sun.xyz));
    float up = smoothstep(-0.06, 0.02, w_sun.y);
    col += float3(1.0, 0.80, 0.52) * (smoothstep(0.9990, 0.9994, s) + pow(s, 180.0) * 0.45 + pow(s, 14.0) * 0.16) * up;
    float m = saturate(dot(d, w_moon.xyz));
    col += float3(0.80, 0.86, 1.0) * (smoothstep(0.99930, 0.99945, m) * 0.80 + pow(m, 260.0) * 0.28 + pow(m, 18.0) * 0.10) * night;
    if (detail && d.y > 0.0)
    {
        float2 q = d.xz / (d.y + 0.35);
        // stars
        float2 sp = q * 46.0, id = floor(sp);
        float h = hash2(id);
        float2 c = frac(sp) - 0.5 - 0.6 * (float2(hash2(id + 7.3), hash2(id + 3.1)) - 0.5);
        float star = step(0.84, h) * smoothstep(0.17, 0.04, length(c)) * (0.35 + 0.65 * frac(h * 91.0));
        col += star * (0.75 + 0.25 * sin(time * 2.0 + h * 400.0) + treble) * night * night * (1.0 - 0.85 * w_misc.x) * smoothstep(0.02, 0.12, d.y) * (1.0 - smoothstep(0.9988, 0.9990, m));
        // northern lights: only when there is music
        float n = noise(float2(q.x * 2.2 + time * 0.04, q.y * 0.6)) * 0.6 + noise(q * 4.5 - time * 0.05) * 0.4;
        float band = smoothstep(0.48, 0.78, n) * smoothstep(0.03, 0.18, d.y) * smoothstep(0.75, 0.25, d.y);
        col += lerp(c_accent.rgb, c_high.rgb, n * 0.4) * band * night * (0.75 * mid_s + 0.35 * bass_s);
        // clouds
        float2 cp = d.xz / (d.y + 0.16) * 1.1 + float2(time * 0.012, 0);
        float cl = smoothstep(0.50, 0.80, fbm(cp)) * smoothstep(0.0, 0.14, d.y);
        float3 cc = lerp(float3(0.05, 0.06, 0.10), lerp(float3(0.96, 0.97, 1.0), float3(1.0, 0.62, 0.45), w_misc.x), max(day, w_misc.x * 0.6));
        col = lerp(col, cc, cl * lerp(0.35, 0.65, day));
    }
    return col;
}

float4 ps_world(float4 pos : SV_Position) : SV_Target
{
    float2 p = float2(pos.x / res.x * 2.0 - 1.0, 1.0 - pos.y / res.y * 2.0);
    return finish(sky(normalize(w_fwd.xyz + w_right.xyz * p.x + w_up.xyz * p.y), true));
}

struct MeshOut { float4 pos : SV_Position; float3 w : TEXCOORD0; float3 n : NORMAL; float3 col : COLOR0; nointerpolation float2 id : TEXCOORD1; };

MeshOut vs_mesh(float3 pos : POSITION, float3 n : NORMAL, float3 col : COLOR0, float4 aux : TEXCOORD0)
{
    MeshOut o;
    float gust = sin(time * 1.1 + pos.x * 0.5 + aux.y) * 0.035 + sin(time * 2.7 + aux.y * 2.0) * (0.010 + 0.05 * bass_s);
    pos.xz += float2(1.0, 0.6) * gust * aux.x;
    o.pos = mul(float4(pos, 1), w_vp);
    o.w = pos; o.n = n; o.col = col; o.id = aux.zw;
    return o;
}

float4 ps_mesh(MeshOut i) : SV_Target
{
    float day = w_sun.w, night = 1.0 - day, mat = i.id.y;
    float3 v = i.w - w_eye.xyz;
    float dist = length(v);
    v /= dist;
    float3 sunc = lerp(float3(1.0, 0.94, 0.82), float3(1.0, 0.55, 0.28), w_misc.x) * smoothstep(-0.05, 0.12, w_sun.y);
    float3 n = i.n;
    float3 col;
    if (mat > 2.5 && mat < 3.5)
    {
        // sea: moving normal, reflected sky, rings leaving the island with the bass
        float fade = saturate(1.0 - dist / (w_eye.w * 14.0));
        float2 p = i.w.xz;
        float2 g = float2(noise(p * 1.7 + time * 0.35) - noise(p * 1.7 + float2(0.5, 0) + time * 0.35),
                          noise(p * 1.7 - time * 0.30) - noise(p * 1.7 + float2(0, 0.5) - time * 0.30));
        float2 q = float2(p.x * 0.8 - p.y * 0.6, p.x * 0.6 + p.y * 0.8) * 4.3;   // finer ripples, turned: hides the noise grid
        g += 0.6 * float2(noise(q + time * 0.7) - noise(q + float2(0.5, 0) + time * 0.7), noise(q - time * 0.6) - noise(q + float2(0, 0.5) - time * 0.6));
        float r = length(p);
        float out_r = max(r - w_eye.w, 0.0);
        float ring = sin(r * 2.4 - time * 2.6) * exp(-out_r * 0.16) * (0.04 + 0.30 * bass_s);
        n = normalize(float3(g.x * 0.30 * fade, 1.0, g.y * 0.30 * fade) + float3(p.x, 0, p.y) / max(r, 0.01) * ring * 0.35 * fade);
        float3 rd = reflect(v, n);
        rd.y = abs(rd.y);
        float fr = 0.06 + 0.94 * pow(1.0 - saturate(dot(-v, n)), 5.0);
        float3 deep = lerp(float3(0.018, 0.045, 0.095), float3(0.03, 0.22, 0.32), day);
        deep = lerp(deep, lerp(float3(0.04, 0.14, 0.19), float3(0.16, 0.52, 0.54), day), exp(-out_r * 0.9) * 0.8);
        col = lerp(deep, sky(rd, false), saturate(fr + 0.12));
        col += c_accent.rgb * max(ring, 0.0) * lerp(0.9, 0.35, day);
        float3 l = day > 0.15 ? w_sun.xyz : w_moon.xyz;
        col += (day > 0.15 ? sunc : float3(0.5, 0.6, 0.8) * night) * pow(saturate(dot(rd, l)), 220.0) * 0.8;
        col = lerp(sky(normalize(float3(v.x, 0.0, v.z)), false), col, exp(-dist / (w_eye.w * 11.0)));
        return finish(col);
    }
    float3 amb = lerp(float3(0.25, 0.32, 0.52), float3(0.42, 0.50, 0.62), day) * (0.70 + 0.30 * n.y);
    amb += float3(0.35, 0.16, 0.12) * w_misc.x * 0.5;
    float wrap = mat > 0.5 ? 0.30 : 0.0;     // leaves let some light through
    float3 light = amb + sunc * saturate((dot(n, w_sun.xyz) + wrap) / (1.0 + wrap)) * 0.95
                 + float3(0.42, 0.52, 0.80) * saturate(dot(n, w_moon.xyz)) * night;
    col = i.col * light;
    float rim = pow(1.0 - saturate(dot(-v, n)), 3.0);
    if (mat > 1.5 && mat < 2.5) col += i.col * (0.10 + 0.55 * night * (0.35 + bass) + 0.35 * rim);   // crystals glow with the bass
    if (mat > 3.5) col += i.col * night * (0.9 + 0.8 * treble);                                     // flowers glow at night
    if (w_moon.w >= 0.0 && abs(i.id.x - w_moon.w) < 0.5)                                             // the artist playing now
        col += lerp(i.col, c_high.rgb, 0.25) * (0.22 + 0.55 * pulse) * lerp(1.0, 0.55, day) + c_accent.rgb * rim * 0.5;
    if (i.w.y < 0.12) col = lerp(col, lerp(float3(0.10, 0.14, 0.20), float3(0.92, 0.96, 0.96), day), 0.55 * smoothstep(0.12, 0.02, i.w.y)); // foam
    return finish(lerp(horizon(v), col, exp(-dist / (w_eye.w * 26.0))));
}
