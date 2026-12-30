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
    float4 wave[128];                                  // .x: oscilloscope waveform, about -1..1
    // The island (link.rs), in logical px of this screen
    float4 isl;                                        // centre x, half width, height, corner radius
    float4 lnk;                                        // screen size, 1 = it hangs from the bottom, 1 = something to draw
    float4 wav[6];                                     // waves: centre x, half width of the source, age (s), amplitude
    float4 wcol[6];                                    // colour of the crest, strength
    float4 tide;     float4 tide2;                     // colour, level 0..1; opacity, phase, strength of the push
    float4 edge;                                       // light along the edges of the screen
    float4 drain;                                      // colour lost, radius within which it is back
    float4 reveal;                                     // transition: 1 = spreads from the island, radius of the front
};

Texture2D tex_cover : register(t0);   // sharp cover, mipmapped (vinyl)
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

// ---------------------------------------------------------------- The island and the picture
static float2 g_p = 0;                             // this pixel, logical px
static float3 g_light = 0;                         // light on the crests of the waves
static float g_shade = 1;                          // contact shadow of the island
static float g_soft = 1;                           // how much the picture bends (a record is not water)

// Distance and direction from the island's edge (a segment, so that the waves have its shape before they get round).
float2 away(float2 p, float cx, float hw, out float r)
{
    float2 v = float2(p.x - cx, p.y - lnk.z * lnk.y);
    v.x = sign(v.x) * max(abs(v.x) - hw, 0.0);
    r = length(v);
    return v / max(r, 0.001);
}

// Every effect draws the picture at the position this returns: it gives way around the island like water around
// a drop, and swells where a wave passes. No extra pass, and nothing to compute when nothing happens.
float4 bend(float4 pos)
{
    [branch] if (lnk.w < 0.5) return pos;
    float2 k = lnk.xy / res;
    float2 p = pos.xy * k, o = 0;
    g_p = p;
    float push = min(0.26 * isl.z, 38.0) * tide2.z * g_soft;
    if (push > 0.05)
    {
        float2 v = p - float2(isl.x, lnk.z * lnk.y);
        float2 q = abs(v) - float2(isl.y, isl.z) + isl.w;
        float2 m = max(q, 0.0);
        float d = max(length(m) + min(max(q.x, q.y), 0.0) - isl.w, 0.0);
        o -= sign(v) * m / max(length(m), 0.001) * push * exp(-d / 85.0);
        g_shade = 1.0 - 0.45 * saturate(push / 30.0) * exp(-d / 34.0);
    }
    [loop] for (int i = 0; i < 6; i++)
    {
        if (wav[i].w <= 0.0) continue;
        float r, age = wav[i].z;
        float2 n = away(p, wav[i].x, wav[i].y, r);
        float x = r - 950.0 * age, w = 60.0 + 75.0 * age;
        float e = exp(-x * x / (w * w));
        if (e < 0.004) continue;
        e *= exp(-0.95 * age);                     // it dies out, and gets longer
        float ph = x / (22.0 + 13.0 * age);
        o -= n * wav[i].w * e * sin(ph) * g_soft;
        // light on the water: uneven, sharper on the crest; a plain wave takes the colours of the picture
        float crest = saturate(cos(ph)) * e;
        float uneven = 0.25 + 1.1 * noise(p / 130.0 + float2(age * 0.8, i * 7.0));
        float3 tint = min(wcol[i].r, min(wcol[i].g, wcol[i].b)) > 0.9 ? lerp(c_accent.rgb, c_high.rgb, 0.3) : wcol[i].rgb;
        g_light += tint * wcol[i].a * uneven * (0.7 * crest * crest * crest + 0.3 * e * e);
    }
    return float4((p + o) / k, pos.zw);
}

float3 link_light(float3 c)
{
    c = saturate(c * g_shade);
    if (drain.x > 0.0)
    {
        float r;
        away(g_p, isl.x, isl.y, r);
        float grey = dot(c, float3(0.30, 0.59, 0.11)) * 0.85;
        c = lerp(c, grey, drain.x * smoothstep(drain.y - 170.0, drain.y + 30.0, r));
    }
    c *= 1.0 + 2.2 * max(g_light.r, max(g_light.g, g_light.b));
    float3 l = g_light * 0.75;
    if (tide2.x > 0.0)
    {
        // a level of light that rises from the bottom, with a living surface
        float surf = lnk.y * (1.0 - tide.w) + 7.0 * sin(g_p.x / 97.0 + tide2.y * 2.1) + 4.0 * sin(g_p.x / 41.0 - tide2.y * 3.3);
        float d = g_p.y - surf;
        float glint = 0.35 + 1.1 * noise(float2(g_p.x / 160.0 - tide2.y * 0.5, tide2.y * 0.3));
        float a = smoothstep(-9.0, 9.0, d) * (0.04 + 0.22 * exp(-max(d, 0.0) / 150.0))
                + glint * (0.16 * exp(-d * d / 50.0) + 0.17 * exp(-abs(d) / 34.0));
        l += tide.rgb * a * tide2.x;
    }
    if (edge.a > 0.0)
    {
        float2 b = min(g_p, lnk.xy - g_p);
        float d = min(b.x, b.y) - 12.0 * exp(-abs(b.x - b.y) / 60.0) * step(max(b.x, b.y), 200.0);
        float alive = 0.82 + 0.18 * sin((g_p.x - g_p.y) / 210.0 + tide2.y * 1.7);
        l += edge.rgb * edge.a * alive * (0.42 * exp(-max(d, 0.0) / 20.0) + 0.38 * exp(-max(d, 0.0) / 95.0));
    }
    return 1.0 - (1.0 - c) * (1.0 - saturate(l));
}

// Final colour. OLED mode (extra.w): near-black becomes true black, so those pixels are switched off.
float4 finish(float3 c)
{
    c = saturate(c);
    [branch] if (lnk.w > 0.5) c = link_light(c);
    if (extra.w > 0.5)
    {
        float m = max(c.r, max(c.g, c.b));
        c *= smoothstep(0.03, 0.13, m);
    }
    return float4(c, 1);
}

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

float4 ps_ribbon(float4 raw : SV_Position) : SV_Target
{
    float4 pos = bend(raw);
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
    return finish(col);
}

// ---------------------------------------------------------------- Lave
float4 ps_lava(float4 raw : SV_Position) : SV_Target
{
    float4 pos = bend(raw);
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
    return finish(col);
}

// ---------------------------------------------------------------- Pochette floutée
float4 ps_cover(float4 raw : SV_Position) : SV_Target
{
    float4 pos = bend(raw);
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
    return finish(col);
}

// ---------------------------------------------------------------- Vinyle (picture disc on a turntable)
float2 rot2(float2 p, float a) { float c = cos(a), s = sin(a); return float2(p.x * c - p.y * s, p.x * s + p.y * c); }
float sd_capsule(float2 p, float2 a, float2 b, float r)
{
    float2 pa = p - a, ba = b - a;
    float h = saturate(dot(pa, ba) / dot(ba, ba));
    return length(pa - ba * h) - r;
}
// Tonearm distance field: arm, headshell, counterweight and pivot. Returns (distance, part: 0 arm, 1 dark).
float2 tonearm(float2 p, float2 piv, float2 tip, float m)
{
    float2 dir = normalize(tip - piv);
    float d = sd_capsule(p, piv, tip, m * 0.0055);
    float2 q = rot2(p - tip, -atan2(dir.y, dir.x));
    float2 hs = abs(q - float2(m * 0.028, 0)) - float2(m * 0.032, m * 0.014);
    float head = length(max(hs, 0)) + min(max(hs.x, hs.y), 0) - m * 0.004;
    float cw = sd_capsule(p, piv - dir * m * 0.035, piv - dir * m * 0.085, m * 0.02);
    float base = length(p - piv) - m * 0.034;
    float dark = min(head, cw);
    float metal = min(d, base);
    return float2(min(metal, dark), dark < metal ? 1.0 : 0.0);
}

float4 ps_vinyl(float4 raw : SV_Position) : SV_Target
{
    g_soft = 0.12;
    float4 pos = bend(raw);
    float m = min(res.x, res.y);
    float2 c = res * 0.5;
    float2 d = pos.xy - c;
    float r = length(d);
    float Rp = m * 0.40 * p0.x;                    // platter
    float Rr = Rp * 0.94;                          // record
    float a = atan2(d.y, d.x);
    float spin = extra.x * PI / 180.0;

    // background: the blurred cover, dark, vignetted, breathing a little with the bass
    float3 bgc = cover_ok > 0.5 ? tex_blur.Sample(smp, pos.xy / res).rgb : c_bg.rgb;
    float3 col = lerp(c_bg.rgb, bgc, 0.6) * 0.42;
    col *= 1.0 - 0.6 * smoothstep(0.25, 1.05, length(d / res.y));
    col += c_accent.rgb * (0.05 + 0.10 * bass_s) * saturate(1.0 - r / (Rp * 2.3));

    // soft shadows of the platter and of the arm
    float2 so = float2(m * 0.010, m * 0.018);
    col *= 1.0 - 0.6 * (1.0 - smoothstep(Rp * 0.94, Rp * 1.14, length(d - so)));
    float2 piv = c + float2(Rp * 1.12, -Rp * 0.80);
    float2 tip = c + float2(Rr * 0.50, -Rr * 0.36);
    float2 armS = tonearm(pos.xy - so * 1.4, piv, tip, m);
    float armShadow = 1.0 - smoothstep(-m * 0.004, m * 0.02, armS.x);

    // platter: dark aluminium with the strobe dots on the rim, turning with the record
    float plat = 1.0 - smoothstep(Rp - 1.0, Rp + 1.0, r);
    if (plat > 0.0)
    {
        float spec = pow(abs(cos(a - 0.8)), 8.0);
        float3 metal = float3(0.30, 0.31, 0.33) * (0.85 + 0.15 * sin(r * 0.7)) + spec * 0.22;
        float dots = abs(frac((a - spin) / (2.0 * PI) * 180.0) - 0.5);
        float rim = smoothstep(Rp * 0.965, Rp * 0.97, r) * (1.0 - smoothstep(Rp * 0.988, Rp * 0.993, r));
        metal = lerp(metal, metal * 0.35, rim * (1.0 - smoothstep(0.18, 0.28, dots)));
        metal *= lerp(1.0, 0.8, 1.0 - smoothstep(Rp * 0.995, Rp, r));   // bevel
        col = lerp(col, metal, plat);
    }

    // record: the cover printed on a picture disc under clear vinyl, black lead-in at the edge
    float disc = 1.0 - smoothstep(Rr - 1.0, Rr + 1.0, r);
    if (disc > 0.0)
    {
        float rn = r / Rr;
        float2 q = rot2(d, -spin) / (Rr * 0.955);       // turning disc coordinates
        float3 cov = cover_ok > 0.5 ? tex_cover.Sample(smp, q * 0.5 + 0.5).rgb : lerp(c_main.rgb, c_accent.rgb, 0.5 + 0.5 * q.y);
        float art = 1.0 - smoothstep(0.952, 0.958, rn);
        float3 vin = lerp(float3(0.025, 0.025, 0.028), cov * (1.0 + 0.06 * pulse), art);
        // fine grooves (constant in screen pixels so they never alias), track gaps, run-out area
        float groove = 0.5 + 0.5 * sin(r * 1.35);
        float gaps = 0.0;
        [unroll] for (int i = 0; i < 4; i++) { float g = 0.50 + i * 0.12; gaps += 1.0 - smoothstep(0.0, 0.0045, abs(rn - g)); }
        float grooved = smoothstep(0.30, 0.31, rn);
        vin *= 1.0 - (0.06 * groove * grooved + 0.25 * gaps) * lerp(1.0, 0.5, art);
        // anisotropic sheen: two opposite wedges of light that stay put while the disc turns
        float wedge = pow(abs(cos(a + 0.75)), 26.0) + 0.35 * pow(abs(cos(a + 0.75)), 4.0);
        float sheen = wedge * grooved * (0.55 + 0.45 * groove) * (0.10 + 0.22 * smoothstep(0.3, 0.95, rn)) * p0.y;
        vin += sheen * lerp(0.9, 0.7, art);
        // clear vinyl gloss and the darker edge
        vin = lerp(vin, vin * 0.7, smoothstep(0.985, 1.0, rn));
        // centre: clear ring, then the spindle
        vin = lerp(vin, vin * 0.82, 1.0 - smoothstep(0.075, 0.08, rn));
        float sp = 1.0 - smoothstep(Rr * 0.016 - 1.0, Rr * 0.016 + 1.0, r);
        float3 steel = float3(0.78, 0.79, 0.82) * (0.7 + 0.3 * saturate(-d.y / (Rr * 0.016)));
        vin = lerp(vin, steel, sp);
        col = lerp(col, vin, disc);
    }
    col *= 1.0 - 0.45 * armShadow;

    // tonearm
    float2 arm = tonearm(pos.xy, piv, tip, m);
    float armA = 1.0 - smoothstep(-1.0, 1.0, arm.x);
    if (armA > 0.0)
    {
        float lit = 0.75 + 0.25 * saturate(1.0 - abs(arm.x) / (m * 0.006));
        float3 armC = arm.y > 0.5 ? float3(0.07, 0.07, 0.08) * (1.2 + 0.4 * lit) : float3(0.74, 0.75, 0.78) * lit;
        col = lerp(col, armC, armA);
    }
    return finish(col);
}

// ---------------------------------------------------------------- Champ d'étoiles
float4 ps_starfield(float4 raw : SV_Position) : SV_Target
{
    float4 pos = bend(raw);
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
    return finish(col);
}

// ---------------------------------------------------------------- Aurore boréale
float4 ps_aurora(float4 raw : SV_Position) : SV_Target
{
    float4 pos = bend(raw);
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
    return finish(col);
}

// ---------------------------------------------------------------- Nébuleuse liquide (calm version)
float4 ps_nebula(float4 raw : SV_Position) : SV_Target
{
    float4 pos = bend(raw);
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
    return finish(col);
}

// ---------------------------------------------------------------- Oscilloscope néon
float wave_at(float x)
{
    float fi = saturate(x) * 127.0;
    int i = (int)floor(fi);
    float f = fi - i;
    f = f * f * (3.0 - 2.0 * f);
    float v = lerp(wave[i].x, wave[min(i + 1, 127)].x, f);
    // a calm idle ripple when nothing plays
    return v + (1.0 - saturate(level * 25.0)) * 0.07 * sin(x * 14.0 + time * 1.6) * sin(x * 3.1 - time * 0.7);
}

float4 ps_scope(float4 raw : SV_Position) : SV_Target
{
    float4 pos = bend(raw);
    float2 uv = pos.xy / res;
    float3 col = c_bg.rgb * 0.6;
    // faint measuring grid
    float2 gq = (pos.xy - res * 0.5) / res.y * 10.0;
    float2 gf = 0.5 - abs(frac(gq) - 0.5);
    col += c_main.rgb * 0.07 * (1.0 - smoothstep(0.0, 0.02, min(gf.x, gf.y)));
    float H = 0.3 * p0.y;
    float e = 1.0 / 127.0;
    float x = uv.x * 0.9 + 0.05;                   // hide the ends
    float wv = wave_at(x);
    float sl = -H * res.y * (wave_at(x + e) - wave_at(x - e)) / (2.0 * e) / (res.x / 0.9);
    float Y = res.y * (0.5 - wv * H);
    float d = abs(pos.y - Y) / sqrt(1.0 + sl * sl);
    float th = (1.5 + 2.5 * bass) * p0.x * res.y / 1080.0;
    float core = 1.0 - smoothstep(th, th + 1.2, d);
    float glow = exp(-d / (th * 7.0 + 1.0)) * (0.45 + 0.7 * level);
    col += c_accent.rgb * glow + lerp(c_accent.rgb, c_high.rgb, 0.75) * core;
    // mirrored ghost
    float Y2 = res.y * (0.5 + wv * H * 0.55);
    float d2 = abs(pos.y - Y2) / sqrt(1.0 + sl * sl * 0.3);
    col += c_main.rgb * exp(-d2 / (th * 5.0 + 1.0)) * 0.3;
    col *= 1.0 - 0.5 * length(uv - 0.5);
    col *= 0.95 + 0.05 * sin(raw.y * PI);          // scanlines
    return finish(col);
}

// ---------------------------------------------------------------- Transition overlay (alpha blended)
float4 ps_blend(float4 pos : SV_Position) : SV_Target
{
    float a = trans * trans * (3.0 - 2.0 * trans);
    float3 c = tex_snap.Sample(smp, pos.xy / res).rgb;         // the snapshot may have another size
    if (reveal.x > 0.5)
    {
        // the new picture spreads from the island like ink in water
        float2 p = pos.xy * lnk.xy / res;
        float r;
        away(p, isl.x, isl.y, r);
        r += 70.0 * (noise(p / 150.0) - 0.5) + 22.0 * (noise(p / 47.0 + 9.0) - 0.5);
        float x = r - reveal.y;
        a = smoothstep(-90.0, 70.0, x);
        float rim = exp(-(x + 20.0) * (x + 20.0) / 1500.0) * 0.30 * saturate(trans * 4.0);
        c = lerp(c, c_accent.rgb, rim);
        a = max(a, rim);
    }
    return float4(c, a);
}

// ---------------------------------------------------------------- Upscale of the effect to screen resolution
float4 ps_blit(float4 pos : SV_Position) : SV_Target
{
    return float4(tex_cover.Sample(smp, pos.xy / res).rgb, 1);
}
