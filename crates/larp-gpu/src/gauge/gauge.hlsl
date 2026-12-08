// The driving gauge (`crate::gauge`): a see-through rev counter in the style of a racing game's, drawn
// over the presented frame with premultiplied alpha. Everything but the text is drawn from distance
// functions; the text comes from a glyph atlas (Fira Sans Condensed SemiBold Italic, SIL Open Font
// License) kept as bytes in a raw buffer.
//
// Gauge space: the dial's diameter is 1, its centre at (0.5, 0.5), y down; the drawn rectangle is
// 1.22 x 1.08 of it (the speed sticks out at the bottom right).

ByteAddressBuffer atlas : register(t0);

cbuffer Gauge : register(b0)
{
    float2 origin;   // the rectangle's top left, in target pixels
    float size;      // the dial's diameter, in target pixels
    float rpm;       // the needle, as a share of the dial's top
    float red;       // where the red zone starts, as a share
    float maxk;      // the dial's top, in thousands
    float gear;      // the gear's glyph (0-9 digits, 10 N, 11 R), below 0 none
    float clutch;    // 1: the clutch is held (the gear circle turns yellow)
    float speed;     // the speed shown, whole units
    float units;     // 0 mph, 1 km/h
    float hdr;       // 1: the target holds ST 2084 codes
    float white;     // nits of the interface's white (HDR)
    float alpha;     // the whole gauge's opacity
    float3 pad;
};

static const uint ATLAS_W = 1024;
static const uint ATLAS_H = 160;
static const float PI = 3.14159265;
static const float START = -135.0; // degrees from straight up, clockwise
static const float SWEEP = 255.0;
static const float R = 0.47;       // the dial's radius

float texel(int2 p)
{
    if (p.x < 0 || p.y < 0 || p.x >= (int)ATLAS_W || p.y >= (int)ATLAS_H)
        return 0.0;
    uint o = (uint)p.y * ATLAS_W + (uint)p.x;
    uint w = atlas.Load(o & ~3u);
    return float((w >> ((o & 3u) * 8u)) & 0xffu) / 255.0;
}

float bilinear(float2 px)
{
    px -= 0.5;
    int2 i = (int2)floor(px);
    float2 f = px - (float2)i;
    float a = texel(i), b = texel(i + int2(1, 0)), c = texel(i + int2(0, 1)), d = texel(i + int2(1, 1));
    return lerp(lerp(a, b, f.x), lerp(c, d, f.x), f.y);
}

// Coverage of the atlas cell (x, y, w, h) drawn over the gauge-space rectangle at `at` with height
// `height` (its width from the cell's shape), at gauge point `p`; `pix` is a pixel in gauge units.
float glyph(float4 cell, float2 at, float height, float2 p, float pix)
{
    float2 extent = float2(height * cell.z / cell.w, height);
    float2 local = (p - at) / extent;
    if (any(local < -0.02) || any(local > 1.02))
        return 0.0;
    // Four taps a pixel: the atlas is larger than the text drawn from it.
    float2 step = (pix * 0.25) / extent * cell.zw;
    float2 px = cell.xy + local * cell.zw;
    return 0.25 * (bilinear(px + float2(-step.x, -step.y)) + bilinear(px + float2(step.x, -step.y))
        + bilinear(px + float2(-step.x, step.y)) + bilinear(px + float2(step.x, step.y)));
}

float4 over(float4 under, float3 colour, float a)
{
    return float4(colour * a + under.rgb * (1.0 - a), a + under.a * (1.0 - a));
}

// Coverage of a band [lo, hi] of `x`, its edges smoothed over a pixel.
float band(float x, float lo, float hi, float pix)
{
    return saturate((x - lo) / pix + 0.5) * saturate((hi - x) / pix + 0.5);
}

float pq(float nits)
{
    const float m1 = 0.1593017578125, m2 = 78.84375, c1 = 0.8359375, c2 = 18.8515625, c3 = 18.6875;
    float y = pow(saturate(nits / 10000.0), m1);
    return pow((c1 + c2 * y) / (1.0 + c3 * y), m2);
}

float4 vs(uint id : SV_VertexID) : SV_Position
{
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

float4 ps(float4 position : SV_Position) : SV_Target
{
    float pix = 1.0 / size;
    float2 p = (position.xy - origin) * pix;
    float2 d = p - 0.5;
    float r = length(d);
    float ang = degrees(atan2(d.x, -d.y));
    float t = (ang - START) / SWEEP;
    bool onArc = t >= 0.0 && t <= 1.0;

    const float3 WHITE = float3(0.96, 0.96, 0.96);
    const float3 RED = float3(0.95, 0.16, 0.18);
    const float3 GREEN = float3(0.16, 0.86, 0.50);
    const float3 YELLOW = float3(1.0, 0.80, 0.16);
    float3 ring = clutch > 0.5 ? YELLOW : GREEN;

    float4 o = 0.0;
    // The dial's tinted glass, darker toward its rim.
    float disc = saturate((R + 0.01 - r) / pix + 0.5);
    o = over(o, float3(0.0, 0.0, 0.0), disc * (0.16 + 0.16 * saturate(r / R)));
    if (onArc)
    {
        // The rim's line, and the red zone inside it.
        o = over(o, WHITE, 0.45 * band(r, R - 0.0025, R + 0.0025, pix));
        if (t >= red)
            o = over(o, RED, 0.9 * band(r, R - 0.026, R - 0.004, pix));
    }
    // Ticks: every thousand long, every two hundred short.
    {
        float m = round(saturate(t) * maxk * 5.0);
        float tickAng = START + SWEEP * (m / (maxk * 5.0));
        float across = abs(ang - tickAng) * (PI / 180.0) * r;
        bool major = fmod(m, 5.0) < 0.5;
        float inner = major ? R - 0.065 : R - 0.028;
        float width = major ? 0.0045 : 0.0024;
        float a = band(r, inner, R - 0.004, pix) * saturate((width - across) / pix + 0.5);
        float3 c = (m / (maxk * 5.0)) >= red ? RED : WHITE;
        o = over(o, c, (major ? 0.9 : 0.5) * a);
    }
    // The thousands.
    for (int k = 0; k <= 12; k++)
    {
        if (k > (int)maxk)
            break;
        float a = radians(START + SWEEP * (k / maxk));
        float2 centre = 0.5 + float2(sin(a), -cos(a)) * (R - 0.115);
        float h = 0.075;
        float w = h * 28.0 / 40.0;
        float cov = glyph(float4(k * 28.0, 116.0, 28.0, 40.0), centre - float2(w, h) * 0.5, h, p, pix);
        o = over(o, (k / maxk) >= red ? RED : WHITE, 0.85 * cov);
    }
    // The needle, from the gear circle out to the ticks, with a faint glow.
    {
        float a = radians(START + SWEEP * clamp(rpm, -0.02, 1.04));
        float2 dir = float2(sin(a), -cos(a));
        float along = dot(d, dir);
        float across = abs(d.x * dir.y - d.y * dir.x);
        float s = saturate((along - 0.085) / (R - 0.02 - 0.085));
        float inside = band(along, 0.085, R - 0.02, pix);
        float w = lerp(0.0065, 0.0025, s);
        o = over(o, WHITE, 0.22 * inside * saturate((w * 3.0 - across) / (pix * 3.0) + 0.5));
        o = over(o, WHITE, 0.97 * inside * saturate((w - across) / pix + 0.5));
    }
    // The gear's circle: dark inside, its ring and its gear in green, yellow with the clutch held.
    {
        float cr = 0.072;
        o = over(o, float3(0.0, 0.0, 0.0), 0.55 * saturate((cr - r) / pix + 0.5));
        o = over(o, ring, 0.95 * band(r, cr - 0.006, cr + 0.006, pix));
        if (gear >= 0.0)
        {
            float h = 0.10;
            float w = h * 64.0 / 112.0;
            float cov = glyph(float4(gear * 64.0, 0.0, 64.0, 112.0), float2(0.5 - w * 0.5, 0.5 - h * 0.52), h, p, pix);
            o = over(o, ring, cov);
        }
    }
    // The speed, right-aligned at the bottom right, shadowed; the units above its right end.
    {
        float h = 0.30;
        float advance = 0.152;
        float right = 1.19;
        float top = 1.06 - h;
        uint v = (uint)max(speed, 0.0);
        uint digits = v >= 100 ? 3 : (v >= 10 ? 2 : 1);
        float shadow = 0.0, cov = 0.0;
        for (uint i = 0; i < digits; i++)
        {
            uint dgt = v % 10u;
            v /= 10u;
            float2 at = float2(right - advance * (i + 1) - 0.02, top);
            float4 cell = float4(dgt * 64.0, 0.0, 64.0, 112.0);
            cov = max(cov, glyph(cell, at, h, p, pix));
            shadow = max(shadow, glyph(cell, at + float2(0.006, 0.008), h, p, pix));
        }
        o = over(o, float3(0.0, 0.0, 0.0), 0.45 * shadow);
        o = over(o, WHITE, cov);
        float lh = 0.075;
        float4 label = units > 0.5 ? float4(768.0, 56.0, 128.0, 56.0) : float4(768.0, 0.0, 128.0, 56.0);
        float lw = lh * 128.0 / 56.0;
        o = over(o, RED, 0.95 * glyph(label, float2(right - lw - 0.015, top - lh + 0.01), lh, p, pix));
    }
    o *= alpha;
    if (hdr > 0.5)
    {
        // ST 2084 codes, the interface's white at `white` nits (premultiplied: the colour, then its cover).
        float3 straight = o.a > 0.0 ? o.rgb / o.a : 0.0;
        float3 lit = pow(straight, 2.2) * white;
        o.rgb = float3(pq(lit.r), pq(lit.g), pq(lit.b)) * o.a;
    }
    return o;
}
