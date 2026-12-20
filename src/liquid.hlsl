// One pixel shader draws every liquid surface: bar, drawer, widgets and the clock digits.
// Shapes are joined with a smooth minimum, which is what makes them neck, merge and snap apart.
cbuffer C : register(b0) {
  float2 off; float2 size;        // target offset in pixels; view size in dips
  float2 origin; float2 screen;   // view origin and screen size in dips, for reflecting the wallpaper
  float time, scale, level, agit;
  float4 accent;
  float n, nr, bevel, morph;      // morph < 0: no digit mask
  float sigma, opacity, calm, gloss;
  float4 shape[40];               // centre xy, half size xy
  float4 extra[40];               // radius, join softness, tint, -
  float4 ripple[8];               // centre xy, age, strength
};
Texture2D wall : register(t0);
Texture2D maskA : register(t1);
Texture2D maskB : register(t2);
SamplerState S : register(s0);

float4 vs(uint id : SV_VertexID) : SV_Position {
  return float4(id == 2 ? 3 : -1, id == 1 ? 3 : -1, 0, 1);  // clockwise, or it is culled
}
float box(float2 p, float2 h, float r) {
  r = min(r, min(h.x, h.y));
  float2 q = abs(p) - h + r;
  return length(max(q, 0)) + min(max(q.x, q.y), 0) - r;
}
float join(float a, float b, float k) {
  float h = max(k - abs(a - b), 0) / k;
  return min(a, b) - h * h * k * .25;
}
// Turns blur back into distance. The divisor lets it keep growing where the blur runs flat.
float digit(Texture2D t, float2 p) { float x = .5 - t.SampleLevel(S, p / size, 0).a; return x * 2.5 * sigma / (1.03 - 4 * x * x); }
float field(float2 p) {
  float d = 1e4;
  [loop] for (int i = 0; i < (int)n; i++)
    d = join(d, box(p - shape[i].xy, shape[i].zw, extra[i].x), max(extra[i].y, .01));
  if (morph >= 0) {
    float g = sigma * 1.3;
    d = join(d, join(digit(maskA, p) + morph * g, digit(maskB, p) + (1 - morph) * g, 9), 9);
  }
  return d;
}
float hash(float2 p) { p = frac(p * float2(123.34, 456.21)); p += dot(p, p + 45.32); return frac(p.x * p.y); }
float noise(float2 p) {
  float2 i = floor(p), f = frac(p); f = f * f * (3 - 2 * f);
  return lerp(lerp(hash(i), hash(i + float2(1, 0)), f.x), lerp(hash(i + float2(0, 1)), hash(i + 1), f.x), f.y);
}
// Thin-film colours, the way oil sits on water.
float3 film(float x) { return .5 + .5 * cos(6.2832 * (x + float3(0, .36, .68))); }
float3 room(float2 p, float lod) { return wall.SampleLevel(S, saturate((origin + p) / screen), lod).rgb; }

float4 ps(float4 pos : SV_Position) : SV_Target {
  float2 p = (pos.xy - off) / scale;
  float d = field(p);
  float cover = saturate(.5 - d * scale);
  float4 o = 0;
  if (d > -1) {                                   // soft shadow, with a little coloured light leaking through
    float s = field(p - float2(0, 6));
    float a = .5 * exp(-pow(max(s, 0) / 10, 2)) * saturate(1 - d / 26);
    o = float4(accent.rgb * a * .16, a);
  }
  if (cover <= 0) return o * opacity;

  float e = .75;
  float2 g = float2(field(p + float2(e, 0)) - d, field(p + float2(0, e)) - d) / e;
  g /= max(length(g), .001);
  float t = saturate(-d / bevel), h = sqrt(max(1 - (1 - t) * (1 - t), 0));
  float2 tilt = g * (1 - t);
  [loop] for (int i = 0; i < (int)nr; i++) {       // rings spreading from a touch
    float2 v = p - ripple[i].xy; float r = length(v), x = r - ripple[i].z * 260;
    tilt += v / max(r, 1) * sin(x * .28) * exp(-x * x / 500) * exp(-ripple[i].z * 2.4) * ripple[i].w;
  }
  float w = noise(p * .045 + time * float2(.5, .9)) - .5, w2 = noise(p * .045 + 40 - time * float2(.8, .4)) - .5;
  tilt += float2(w, w2) * agit * t;
  float3 N = normalize(float3(tilt, h + .08));

  // Body: dark water that faintly shows the wallpaper beneath it.
  float edge = pow(1 - N.z, 1.35);
  float3 under = room(p - N.xy * 26, 2.5);
  float3 c = float3(.018, .020, .034) + under * .20 * (1 - calm * .55);
  float q = noise(p * .011 + time * .03) + .5 * noise(p * .027 - time * .05);
  c += film(q * 1.5 + p.x * .0012) * (.030 - .016 * calm);      // oil sheen, kept low so text stays readable
  // Rim: mirror of the wallpaper plus the rainbow film.
  c += room(p + N.xy * 190, 1.5) * edge * 1.25 + room(p * float2(1, .55) + N.xy * 120, 2) * gloss;
  c += film(edge * 1.15 + q * .9 + (p.x + p.y) * .0018) * edge * .80;

  float tint = 0;
  [loop] for (int j = 0; j < (int)n; j++)
    if (extra[j].z > 0) tint += extra[j].z * exp(-max(box(p - shape[j].xy, shape[j].zw, extra[j].x) + 8, 0) / 9);
  c += accent.rgb * saturate(tint) * .5;

  if (level >= 0) {                                // a tool's value is how full it is
    float top = size.y - 28 - level * (size.y - 56);
    float y = top + (sin(p.x * .052 + time * 2.1) * 2.6 + sin(p.x * .093 - time * 3.0) * 1.6) * (.45 + agit * 5);
    float m = saturate((p.y - y) * scale + .5);
    float depth = saturate((p.y - y) / 130);
    float3 fill = accent.rgb * lerp(1.0, .62, depth) + film(q * 1.3 + depth * .5) * .10 + edge * .30;
    c = lerp(c, fill, m * .96);
    c += exp(-pow((p.y - y - 1) / 1.5, 2)) * .45;
  }
  float3 L = normalize(float3(-.45, -.80, .42)), L2 = normalize(float3(.55, .75, .40));
  c += pow(saturate(dot(N, L)), 30) * 1.1 + pow(saturate(dot(N, L2)), 22) * .22;
  c = c / (1 + max(c - .85, 0));
  return lerp(o, float4(c, 1), cover) * opacity;
}
