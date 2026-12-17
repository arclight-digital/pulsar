// holiday.frag -- Pulsar's second wallpaper shader set, for holiday and
// easter-egg themes.
//
// Shares theme.frag's uniform contract, OKLab color math, soft-knee rolloff,
// quiet corner, and grain + triangular dither so render-theme-wallpapers drives
// it with the exact same [[wallpaper.render]] knobs (selecting it with
// set = "holiday"). Look files live in assets/shaders/holiday/ and are
// appended in assets/shaders/holiday/looks.json order.
uniform vec2  u_resolution;
uniform float u_time;
uniform float u_theme;   // 0 = night, 1 = dawn
uniform float u_look;    // 0 bough 1 tinsel 2 hearth (holiday/looks.json)

uniform vec3  u_ga, u_gb;         // night ground: far (upper right), near (light side)
uniform vec3  u_da, u_db;         // dawn ground: bottom, top
uniform vec3  u_c1, u_c2, u_c3;   // lights: primary accent (crimson), secondary (pine), highlight (gold)
uniform vec3  u_c4;               // contrast accent (frost / ice / berry)
uniform vec3  u_star;
uniform float u_desat;
uniform float u_gain;
uniform float u_stars;
uniform float u_down;
uniform float u_wash;
uniform float u_fold;
uniform vec2  u_seed;
uniform vec2  u_dir;
uniform vec2  u_bloom;
uniform float u_beam;
uniform float u_quiet;
uniform float u_glow;
uniform float u_signal;
uniform float u_grain;
uniform float u_web;
uniform float u_live;

float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
float hashS(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}
float vnoise(vec2 p) {
    vec2 i = floor(p), f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + vec2(1.0, 0.0)), f.x),
               mix(hash(i + vec2(0.0, 1.0)), hash(i + vec2(1.0, 1.0)), f.x), f.y);
}
float fbm(vec2 p) {
    float a = 0.5, s = 0.0;
    for (int i = 0; i < 5; i++) { s += a * vnoise(p); p = p * 2.03 + 11.7; a *= 0.5; }
    return s;
}
float starLayer(vec2 uv, float scale, float density, float size, float tw) {
    vec2 g = uv * scale;
    vec2 id = floor(g);
    if (hash(id) < 1.0 - density) return 0.0;
    vec2 pos = vec2(hash(id + vec2(3.1, 1.7)), hash(id + vec2(7.7, 9.2)));
    float ppc = u_resolution.y / scale;
    vec2 v = (fract(g) - pos) * ppc;
    float b = hash(id + vec2(5.5, 2.2));
    float r = clamp(ppc / sqrt(2.0 * size) * 0.55, 0.45, 1.1) * (0.8 + 0.4 * b);
    float dp2 = dot(v, v);
    vec2 fc = fract(g);
    float edge = min(min(fc.x, 1.0 - fc.x), min(fc.y, 1.0 - fc.y)) * ppc;
    float gr = min(r * 3.5, ppc * 0.12);
    float star = 1.3 * exp(-dp2 / (r * r))
               + 0.32 * exp(-sqrt(dp2) / gr) * smoothstep(0.0, gr * 3.0, edge);
    float L = r * (7.0 + 9.0 * b);
    float cross = exp(-abs(v.x) / L * 2.5) * exp(-v.y * v.y / (r * r * 0.3))
                + exp(-abs(v.y) / L * 2.5) * exp(-v.x * v.x / (r * r * 0.3));
    star += cross * 0.55 * smoothstep(0.86, 1.0, b) * smoothstep(0.0, L, edge);
    float twk = 1.0 - tw * 0.35 * (0.5 + 0.5 * sin(u_time * (0.8 + b * 1.6) + hash(id + 1.3) * 6.2831));
    return star * (0.4 + 0.6 * b) * twk;
}

// ---- OKLab mixing -------------------------------------------------------
vec3 toLin(vec3 c) { return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), step(0.04045, c)); }
vec3 toSrgb(vec3 c) { c = max(c, 0.0); return mix(c * 12.92, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, step(0.0031308, c)); }
float gauss(float x) { return exp(-x * x); }
vec3 toLab(vec3 c) {
    c = toLin(c);
    vec3 lms = vec3(0.4122214708 * c.r + 0.5363325363 * c.g + 0.0514459929 * c.b,
                    0.2119034982 * c.r + 0.6806995451 * c.g + 0.1073969566 * c.b,
                    0.0883024619 * c.r + 0.2817188376 * c.g + 0.6299787005 * c.b);
    lms = pow(max(lms, 0.0), vec3(1.0 / 3.0));
    return vec3(0.2104542553 * lms.x + 0.7936177850 * lms.y - 0.0040720468 * lms.z,
                1.9779984951 * lms.x - 2.4285922050 * lms.y + 0.4505937099 * lms.z,
                0.0259040371 * lms.x + 0.7827717662 * lms.y - 0.8086757660 * lms.z);
}
vec3 fromLab(vec3 L) {
    vec3 lms = vec3(L.x + 0.3963377774 * L.y + 0.2158037573 * L.z,
                    L.x - 0.1055613458 * L.y - 0.0638541728 * L.z,
                    L.x - 0.0894841775 * L.y - 1.2914855480 * L.z);
    lms = lms * lms * lms;
    return toSrgb(vec3( 4.0767416621 * lms.x - 3.3077115913 * lms.y + 0.2309699292 * lms.z,
                       -1.2684380046 * lms.x + 2.6097574011 * lms.y - 0.3413193965 * lms.z,
                       -0.0041960863 * lms.x - 0.7034186147 * lms.y + 1.7076147010 * lms.z));
}
vec3 mixo(vec3 a, vec3 b, float t) { return fromLab(mix(toLab(a), toLab(b), clamp(t, 0.0, 1.0))); }
vec3 grey(vec3 c, float amt) { vec3 l = toLab(c); return fromLab(vec3(l.x, l.yz * (1.0 - amt))); }

vec3 knee(vec3 x) {
    const float k = 0.65;
    vec3 over = max(x - k, 0.0);
    return min(x, vec3(k)) + (1.0 - k) * (1.0 - exp(-over / (1.0 - k)));
}

vec2 uv;
float r, theme;
bool wantDawn;
vec3 dawnBase;

void holidayLook(float look, out vec3 nightN, out vec3 dawnN, out vec3 emitN);
void quietCorner(inout vec3 night, inout vec3 dawn);

void main() {
    uv = (gl_FragCoord.xy - 0.5 * u_resolution) / u_resolution.y;
    r = length(uv);
    theme = clamp(u_theme, 0.0, 1.0);
    wantDawn = theme > 0.0;
    dawnBase = mix(u_da, u_db, smoothstep(-0.5, 0.5, uv.y));

    vec3 night, dawn, emitN;
    holidayLook(floor(clamp(u_look, 0.0, 2.0) + 0.5), night, dawn, emitN);
    night = knee(night + emitN * u_glow);
    quietCorner(night, dawn);

    vec3 col = mix(night, dawn, theme);

    // luminance-proportional grain and +-1-step triangular dither (matches theme.frag)
    vec2 nseed = gl_FragCoord.xy + floor(fract(u_time) * 60.0) * vec2(113.0, 71.0);
    float g = hashS(nseed) - 0.5;
    float brightness = dot(col, vec3(0.33));
    col += g * (0.011 + 0.042 * brightness) * mix(1.0, 0.45, theme) * u_grain;
    col += (hashS(nseed + 0.37) + hashS(nseed + 91.7) - 1.0) / 255.0;
    gl_FragColor = vec4(clamp(col, 0.0, 1.0), 1.0);
}
