// holiday/shared.glsl -- helpers, sky, bokeh, snowfall, diffraction, quiet
// corner, and u_look dispatch for the holiday and easter-egg shader set.

mat2 rot2(float a) {
    float c = cos(a), s = sin(a);
    return mat2(c, -s, s, c);
}

float fbm3n(vec2 p) {
    float a = 0.5, s = 0.0;
    for (int i = 0; i < 3; i++) { s += a * vnoise(p); p = p * 2.03 + 11.7; a *= 0.5; }
    return s / 0.875;
}

float sdSeg(vec2 p, vec2 a, vec2 b, out float t) {
    vec2 pa = p - a, ba = b - a;
    t = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * t);
}

float litSideH(vec2 p) { return smoothstep(1.05, -0.55, dot(p, normalize(-u_dir))); }

float holidayStars(float look) {
    vec2 s = uv + u_seed + vec2(look * 41.3, look * 17.9);
    return starLayer(s, 105.0, 0.028, 560.0, u_live) + starLayer(s, 26.0, 0.044, 240.0, u_live);
}

vec3 holidayNightBase(vec2 p) {
    vec3 base = mix(u_ga, u_gb, litSideH(p));
    base *= 1.0 - 0.32 * smoothstep(0.55, 1.15, length(p));
    base += u_c2 * u_down * 0.35 * pow(smoothstep(-0.30, 0.60, p.y), 1.7);
    return base;
}

// Thin-film spectral interference ramp for subtle optical diffraction glints.
vec3 thinFilm(float phase) {
    return 0.5 + 0.5 * cos(6.2831853 * (phase + vec3(0.0, 0.33, 0.67)));
}

// Realistic out-of-focus fast-lens bokeh disc field with subtle bright outer
// aperture rim, evaluated over a 3x3 cell neighborhood so large orbs never clip.
vec3 bokehField(vec2 p, float scale, float density, float minR, float maxR,
                float softEdge, float rimAmt, vec2 seedOff,
                vec3 colA, vec3 colB, vec3 colC, float wA, float wB) {
    vec2 g = p * scale + seedOff;
    vec2 id0 = floor(g);
    vec2 f0 = fract(g);
    vec3 acc = vec3(0.0);
    for (int j = -1; j <= 1; j++) {
        for (int i = -1; i <= 1; i++) {
            vec2 cell = id0 + vec2(float(i), float(j));
            float h0 = hash(cell + seedOff * 0.37);
            if (h0 < 1.0 - density) continue;
            vec2 jitter = vec2(hash(cell + vec2(12.7, 4.1)), hash(cell + vec2(29.3, 19.7)));
            vec2 off = vec2(float(i), float(j)) + 0.15 + 0.70 * jitter - f0;
            float d = length(off);
            float rad = mix(minR, maxR, hash(cell + vec2(5.3, 41.2)));
            if (d > rad + softEdge * 2.5) continue;
            float disc = smoothstep(rad + softEdge, rad - softEdge, d);
            float rim = gauss((d - rad * 0.86) / max(rad * 0.14, softEdge * 0.75)) * rimAmt;
            float inner = disc * (0.68 + 0.32 * smoothstep(rad, 0.0, d)) + rim * smoothstep(rad + softEdge, rad * 0.60, d);
            float bright = 0.45 + 0.55 * hash(cell + vec2(71.1, 13.7));
            float pick = hash(cell + vec2(91.7, 3.3));
            vec3 c = pick < wA ? colA : (pick < wA + wB ? colB : colC);
            acc += c * inner * bright;
        }
    }
    return acc;
}

// Drifting multi-scale snowflakes (evaluated across 3x3 cells so soft flakes
// never clip at cell boundaries).
float snowField(vec2 p, float scale, float density, float rad, float blur, vec2 drift) {
    vec2 g = (p + drift) * scale;
    vec2 id0 = floor(g);
    vec2 f0 = fract(g);
    float s = 0.0;
    for (int j = -1; j <= 1; j++) {
        for (int i = -1; i <= 1; i++) {
            vec2 cell = id0 + vec2(float(i), float(j));
            if (hash(cell + vec2(3.7, 8.9)) < 1.0 - density) continue;
            vec2 pos = vec2(hash(cell + vec2(17.1, 31.4)), hash(cell + vec2(43.2, 11.8)));
            float rj = rad * (0.55 + 0.70 * hash(cell + vec2(61.5, 2.1)));
            vec2 off = vec2(float(i), float(j)) + pos - f0;
            float d = length(off);
            float b = 0.45 + 0.55 * hash(cell + vec2(9.4, 53.6));
            s += smoothstep(rj + blur, rj - blur * 0.4, d) * b;
        }
    }
    return clamp(s, 0.0, 1.5);
}

// Forward declarations for the looks in holiday/looks.json
void bough(vec2 uv, out vec3 nightN, out vec3 dawnN, out vec3 emitN);
void tinsel(vec2 uv, out vec3 nightN, out vec3 dawnN, out vec3 emitN);
void hearth(vec2 uv, out vec3 nightN, out vec3 dawnN, out vec3 emitN);

void holidayLook(float look, out vec3 nightN, out vec3 dawnN, out vec3 emitN) {
    if (look < 0.5) {
        bough(uv, nightN, dawnN, emitN);
    } else if (look < 1.5) {
        tinsel(uv, nightN, dawnN, emitN);
    } else {
        hearth(uv, nightN, dawnN, emitN);
    }
}

// Calm the top-right quick settings corner and top bar strip toward the ground
// without washing out mid-right artwork below the quick-settings card.
void quietCorner(inout vec3 night, inout vec3 dawn) {
    float aspect = u_resolution.x / u_resolution.y;
    vec2 qc = (uv - vec2(0.5 * aspect, 0.5)) * vec2(1.02, 1.80);
    float quiet = exp(-dot(qc, qc) * 2.6) * u_quiet;
    float bar = smoothstep(0.36, 0.50, uv.y) * 0.34 * u_quiet;
    night = mix(night, u_ga, clamp(quiet * 0.85 + bar, 0.0, 1.0));
    if (wantDawn) dawn = mixo(dawn, mix(u_da, u_db, 0.5), clamp(quiet * 0.78 + bar * 0.7, 0.0, 1.0));
}
