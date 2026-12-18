// WallMusic effects. Each effect is a full-screen pixel shader; the vertex shader draws one big triangle.
cbuffer Globals : register(b0)
{
    float2 res;      float time;    float trans;      // render size, integrated effect time, transition alpha
    float bass;      float mid;     float treble;     float level;
    float bass_s;    float mid_s;   float pulse;      float beat;   // *_s: slow, soft-smoothed values
    float energy;    float mood;    float cover_ok;   float angle;
    float4 c_bg;     float4 c_main; float4 c_accent;  float4 c_high;  float4 c_shadow;
    float4 spec[16];                                   // .x = band value
    float4 blobs[6];                                   // lava: x, y, radius (reference px, height = 1080)
    float4 extra;                                      // x: cover angle, y: star depth
    float4 p0;       float4 p1;                        // per-effect settings (render::EFFECT_PARAMS)
};

Texture2D tex_cover : register(t0);   // sharp cover (spectrum)
Texture2D tex_blur  : register(t1);   // blurred cover (cover effect)
Texture2D tex_snap  : register(t2);   // last frame of the previous track/effect (transition)
SamplerState smp : register(s0);

float4 vs_main(uint id : SV_VertexID) : SV_Position
{
    float2 p = float2((id << 1) & 2, id & 2);
    return float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
}

static const float PI = 3.14159265;
float hash1(float n) { return frac(sin(n * 127.1) * 43758.5453); }
float hash2(float2 p) { return frac(sin(dot(p, float2(127.1, 311.7))) * 43758.5453); }
float noise(float2 p)
{
    float2 i = floor(p), f = frac(p);
    f = f * f * (3.0 - 2.0 * f);
    return lerp(lerp(hash2(i), hash2(i + float2(1, 0)), f.x), lerp(hash2(i + float2(0, 1)), hash2(i + float2(1, 1)), f.x), f.y);
}
float fbm(float2 p)
{
    float v = 0.0, a = 0.5;
    [unroll] for (int i = 0; i < 5; i++) { v += a * noise(p); p *= 2.03; a *= 0.5; }
    return v;
}
float3 over(float3 dst, float3 src, float a) { return lerp(dst, src, saturate(a)); }

// ---------------------------------------------------------------- Rubans
float4 ribbon_grad(float g)
{
    // stops: 0 transparent, .3 main(160), .45 highlight(200..), .6 main(160), 1 shadow(120)
    float4 m = float4(c_main.rgb, 160.0 / 255.0);
    float4 h = float4(c_high.rgb, (200.0 + 25.0 * pulse) / 255.0);
    float4 s = float4(c_shadow.rgb, 120.0 / 255.0);
    float4 t = float4(c_main.rgb, 0.0);
    if (g < 0.3) return lerp(t, m, g / 0.3);
    if (g < 0.45) return lerp(m, h, (g - 0.3) / 0.15);
    if (g < 0.6) return lerp(h, m, (g - 0.45) / 0.15);
    return lerp(m, s, (g - 0.6) / 0.4);
}

float4 ps_ribbon(float4 pos : SV_Position) : SV_Target
{
    float2 q = pos.xy / res.y * 1080.0;           // reference pixels (height 1080)
    float px = 1080.0 / res.y;                     // one screen pixel in reference units (anti-aliasing)
    float3 col = c_bg.rgb;
    float n = p0.x;                                // ribbon count
    float s = 1080.0 / max(n - 3.0, 1.0);
    // Soft reaction: slow bass only, small amplitude change.
    float ampk = 1.0 + 0.25 * bass_s;
    [loop] for (int i = 0; i < 15; i++)
    {
        float fi = i;
        if (fi >= n) break;
        float by = fi * s + s * 0.5;
        float amp = lerp(50.0, 150.0, hash1(fi + 1.3)) * lerp(1.0, ampk, 0.4 + 0.6 * hash1(fi + 7.1)) * p0.y;
        float fr = lerp(0.002, 0.005, hash1(fi + 2.7));
        float sp = lerp(0.01, 0.03, hash1(fi + 3.1));
        float mfr = lerp(0.001, 0.003, hash1(fi + 4.9));
        float ph = hash1(fi + 5.5) * 6.28 + time * sp * 50.0;
        float o = sin(q.x * fr + ph) * amp + cos(q.x * mfr - ph) * 50.0;
        float top = by + o;
        float bottom = top + (120.0 + sin(q.x * 0.005) * 60.0) * p0.z;
        float inside = smoothstep(top - px, top + px, q.y) * (1.0 - smoothstep(bottom - px, bottom + px, q.y));
        if (inside <= 0.0) continue;
        float4 c = ribbon_grad(saturate((q.y - (by - 100.0)) / 200.0));
        col = over(col, c.rgb, c.a * inside);
    }
    return float4(col, 1);
}

// ---------------------------------------------------------------- Lave
float4 ps_lava(float4 pos : SV_Position) : SV_Target
{
    float2 q = pos.xy / res.y * 1080.0;
    float3 col = c_bg.rgb;
    [unroll] for (int i = 0; i < 6; i++)
    {
        float r = blobs[i].z * (1.0 + 0.15 * bass_s) * p0.x;
        float d = length(q - blobs[i].xy) / r;
        if (d >= 1.0) continue;
        float4 c = d < 0.6 ? lerp(float4(c_main.rgb, (120.0 + 60.0 * pulse) / 255.0), float4(c_accent.rgb, (40.0 + 30.0 * bass_s) / 255.0), d / 0.6)
                           : lerp(float4(c_accent.rgb, (40.0 + 30.0 * bass_s) / 255.0), float4(c_bg.rgb, 0.0), (d - 0.6) / 0.4);
        float3 src = c.rgb * saturate(c.a * p0.y);
        col = 1.0 - (1.0 - col) * (1.0 - src);   // screen blend
    }
    return float4(col, 1);
}

// ---------------------------------------------------------------- Pochette floutée
float4 ps_cover(float4 pos : SV_Position) : SV_Target
{
    float2 uv = pos.xy / res;
    float3 col;
    if (cover_ok > 0.5)
    {
        float aspect = res.x / res.y;
        float s = (1.0 + 0.04 * bass_s + 0.02 * sin(time)) * p0.x;
        float2 drift = float2(sin(time * 0.7), cos(time * 0.5)) * 0.02;
        float2 c = (uv - 0.5 + drift) / s;
        c.y /= aspect;                             // the square cover fills the screen width
        col = tex_blur.Sample(smp, c + 0.5).rgb;
        col *= 1.0 - (110.0 - 50.0 * pulse) / 255.0;
    }
    else
    {
        col = lerp(c_bg.rgb, c_shadow.rgb, (uv.x + uv.y) * 0.5);
    }
    float v = length((uv - 0.5) * float2(res.x / max(res.x, res.y), res.y / max(res.x, res.y))) / 0.7 * 2.0;
    col *= 1.0 - saturate((170.0 / 255.0) * p0.y) * saturate((v - 0.5) / 0.5);
    return float4(col, 1);
}

// ---------------------------------------------------------------- Spectre circulaire
float band(float x)   // x in 0..15, interpolated
{
    int j = (int)floor(x);
    float f = x - j;
    return lerp(spec[j].x, spec[min(j + 1, 15)].x, f);
}

float4 ps_spectrum(float4 pos : SV_Position) : SV_Target
{
    float2 c = res * 0.5;
    float2 d = pos.xy - c;
    float r = length(d);
    float R = min(res.x, res.y) * 0.15 * p0.x;
    float3 col = c_bg.rgb;
    // glow
    float g = saturate(1.0 - r / (R * (3.0 + bass)));
    col = over(col, c_accent.rgb, g * (60.0 + 90.0 * bass) / 255.0);

    // bars: 96 around the ring, 16 bands mirrored in 4 quadrants
    const float BARS = 96.0;
    float a = atan2(d.x, -d.y) / (2.0 * PI);        // 0 at top, clockwise
    a = frac(a - angle / 360.0);
    float slot = a * BARS;
    float idx = floor(slot);
    float k = fmod(idx, BARS / 2.0);
    if (k >= BARS / 4.0) k = BARS / 2.0 - 1.0 - k;
    float v = band(k / (BARS / 4.0 - 1.0) * 15.0);
    float r0 = R * (1.08 + 0.06 * pulse);
    float len = 6.0 + v * R * 1.1 * p0.y;
    float across = abs(frac(slot) - 0.5) * (2.0 * PI * r / BARS);  // distance from bar centre line (px)
    float bw = max(1.5, 2.0 * PI * r0 / BARS * 0.55) * 0.5;
    float aa = 1.0;
    float inBar = (1.0 - smoothstep(bw - aa, bw + aa, across)) * smoothstep(r0 - aa, r0 + aa, r) * (1.0 - smoothstep(r0 + len - aa, r0 + len + aa, r));
    float t = idx / BARS;
    float kk = abs(t - 0.5) * 2.0;
    col = over(col, lerp(c_accent.rgb, c_high.rgb, kk), inBar * (150.0 + 105.0 * v) / 255.0);

    // cover in the centre, slowly rotating
    float s = 1.0 + 0.04 * pulse;
    if (r < R * s)
    {
        float ca = cos(extra.x * PI / 180.0), sa = sin(extra.x * PI / 180.0);
        float2 p = d / (R * s);
        float2 uv = float2(p.x * ca + p.y * sa, -p.x * sa + p.y * ca) * 0.5 + 0.5;
        float3 cov = cover_ok > 0.5 ? tex_cover.Sample(smp, uv).rgb : c_main.rgb;
        float edge = 1.0 - smoothstep(R * s - 1.5, R * s, r);
        col = over(col, cov, edge);
    }
    float ring = 1.0 - smoothstep(1.0, 2.5, abs(r - (R + 2.0)));
    col = over(col, float3(1, 1, 1), ring * (60.0 + 120.0 * pulse) / 255.0);
    return float4(col, 1);
}

// ---------------------------------------------------------------- Champ d'étoiles
float4 ps_starfield(float4 pos : SV_Position) : SV_Target
{
    float2 c = res * 0.5;
    float2 p = (pos.xy - c) / res.y;               // centred, height = 1
    float3 col = c_bg.rgb;
    float neb = saturate(1.0 - length(p) / 0.75);
    col = over(col, c_main.rgb, neb * (70.0 + 60.0 * bass) / 255.0);
    float speed = extra.z;                         // depth units per second (for streaks)
    [loop] for (int L = 0; L < 6; L++)
    {
        float depth = frac(L / 6.0 + extra.y);       // 0 = far, 1 = near
        float scale = lerp(14.0, 0.6, depth);
        float fade = smoothstep(0.0, 0.25, depth) * (1.0 - smoothstep(0.92, 1.0, depth));
        float2 g = p * scale * 3.0 + L * 17.3;
        float2 cell = floor(g);
        float2 f = frac(g) - 0.5;
        float h = hash2(cell + L * 3.1);
        if (h < 1.0 - 0.45 * p0.x) continue;
        float2 star = (float2(hash2(cell + 1.7), hash2(cell + 9.2)) - 0.5) * 0.7;
        float2 dv = f - star;
        // stretch along the radial direction when flying fast
        float2 radial = normalize(p + 1e-5);
        float along = dot(dv, radial), side = dot(dv, float2(-radial.y, radial.x));
        float stretch = 1.0 + speed * 25.0 * depth;
        float dist = length(float2(along / stretch, side));
        float size = lerp(0.015, 0.06, depth) * p0.y;
        float b = (1.0 - smoothstep(size * 0.4, size, dist)) * fade;
        float3 sc = h > 0.85 ? c_accent.rgb : c_high.rgb;
        col += sc * b;
    }
    return float4(col, 1);
}

// ---------------------------------------------------------------- Aurore boréale
float4 ps_aurora(float4 pos : SV_Position) : SV_Target
{
    float2 uv = float2(pos.x / res.x, 1.0 - pos.y / res.y);
    float2 p = uv; p.x *= res.x / res.y;
    float3 col = c_bg.rgb * (0.6 + 0.6 * uv.y);
    [loop] for (int i = 0; i < 3; i++)
    {
        float fi = i;
        if (fi >= p0.x) break;
        float t = time * (0.05 + 0.03 * fi);
        float x = p.x * (1.0 + 0.4 * fi) + t + fi * 3.1;
        float curtain = fbm(float2(x, t * 0.5 + fi * 7.0));
        float center = 0.5 + 0.5 * (curtain - 0.5) + 0.1 * fi;
        float d = uv.y - center;
        float bandv = exp(-d * d * (26.0 - 10.0 * bass_s));
        float rays = 0.55 + 0.45 * fbm(float2(x * 9.0, uv.y * 1.5 - t * 4.0));
        float upper = smoothstep(-0.2, 0.3, d);
        float3 c = lerp(c_main.rgb, c_accent.rgb, saturate(uv.y * 1.2 + 0.3 * sin(fi + t)));
        c = lerp(c, c_high.rgb, 0.2 * pulse);
        col += c * bandv * rays * (0.35 + 0.45 * mid_s + 0.2 * pulse) * (1.0 - 0.6 * upper) * p0.y;
    }
    col *= 1.0 - 0.35 * length(uv - 0.5);
    return float4(col, 1);
}

// ---------------------------------------------------------------- Nébuleuse liquide (calm version)
float4 ps_nebula(float4 pos : SV_Position) : SV_Target
{
    float2 uv = float2(pos.x / res.x, 1.0 - pos.y / res.y);
    float2 p = uv - 0.5; p.x *= res.x / res.y;
    p *= p0.x;                                     // zoom
    float t = time * 0.06;
    float2 q = float2(fbm(p * 2.0 + t), fbm(p * 2.0 + float2(5.2, 1.3) - t));
    float2 r = float2(fbm(p * 2.0 + 4.0 * p0.y * q + float2(1.7, 9.2) + t * 1.5), fbm(p * 2.0 + 4.0 * p0.y * q + float2(8.3, 2.8) - t));
    float f = fbm(p * 2.0 + (3.0 + 0.8 * bass_s) * r);   // was 3 + 2.5 * bass: too jumpy
    float3 col = lerp(c_bg.rgb, c_main.rgb, saturate(f * f * 2.2));
    col = lerp(col, c_accent.rgb, saturate(length(q) * 0.55 * (0.7 + 0.4 * mid_s)));
    col = lerp(col, c_high.rgb, saturate(r.x * r.x * 0.5 * (0.3 + 0.4 * mid_s + 0.15 * pulse)));
    col *= (0.7 + 0.5 * f + 0.08 * pulse) * p0.z;
    col *= 1.0 - 0.45 * length(uv - 0.5);
    return float4(col, 1);
}

// ---------------------------------------------------------------- Transition overlay (alpha blended)
float4 ps_blend(float4 pos : SV_Position) : SV_Target
{
    float a = trans * trans * (3.0 - 2.0 * trans);
    return float4(tex_snap.Load(int3(pos.xy, 0)).rgb, a);
}

// ---------------------------------------------------------------- Upscale of the effect to screen resolution
float4 ps_blit(float4 pos : SV_Position) : SV_Target
{
    return float4(tex_cover.Sample(smp, pos.xy / res).rgb, 1);
}
