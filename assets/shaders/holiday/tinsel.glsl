// holiday/tinsel.glsl -- Tinsel (u_look 1): sweeping translucent holiday silk
// and metallic tinsel ribbons twisting diagonally across the frame in OKLab
// crimson, evergreen, and fairy-light gold, with pinpoint metallic glints and
// soft holiday bokeh sparks.

// One 3D-twisting translucent silk ribbon evaluated along diagonal coordinate s.
// Returns vec4(bodyAlpha, edgeFresnel, specularSheen, twistPeak).
vec4 silkRibbon(vec2 p, float angle, float yOff, float freq, float phase,
                float amp, float baseW, float driftSeed, float t) {
    vec2 q = rot2(angle) * p;
    float s = q.x;
    float warp = (fbm3n(vec2(s * 0.85 + driftSeed, t * 0.02 + driftSeed * 1.7)) - 0.5) * 0.14;
    float spine = yOff + amp * sin(s * freq + phase + t * 0.03)
                + amp * 0.34 * cos(s * freq * 1.75 - phase * 0.6) + warp;
    float d = q.y - spine;

    float twist = sin(s * (freq * 0.78) + phase * 1.3 + 0.5);
    float w = baseW * (0.24 + 0.76 * sqrt(twist * twist + 0.04));
    float u = d / max(w, 1e-4);
    float au = abs(u);
    if (au > 1.8) return vec4(0.0);

    float body = smoothstep(1.06, 0.82, au) * (0.48 + 0.52 * sqrt(max(1.0 - min(au, 1.0) * min(au, 1.0), 0.0)));
    float edge = gauss((au - 0.90) / 0.11) * smoothstep(1.22, 0.95, au);
    float sheen = pow(max(1.0 - abs(u - 0.22 * twist), 0.0), 7.0) * smoothstep(1.05, 0.70, au);
    float twistPeak = gauss(twist / 0.38) * smoothstep(1.1, 0.4, au);
    return vec4(body, edge, sheen, twistPeak);
}

void tinsel(vec2 uv, out vec3 nightN, out vec3 dawnN, out vec3 emitN) {
    float t = u_time * u_live;
    vec3 cCrimson = mixo(u_c1, vec3(0.84, 0.14, 0.22), 0.35);
    vec3 cPine = u_c2;
    vec3 cGold = u_c3;
    vec3 cWarmHi = mixo(cGold, u_star, 0.42);

    vec4 rPineBack = silkRibbon(uv, -0.34, -0.10, 2.35, 0.65, 0.14, 0.155,  1.2, t);
    vec4 rCrimson  = silkRibbon(uv, -0.30, -0.02, 2.65, 2.15, 0.16, 0.135,  4.7, t);
    vec4 rGold     = silkRibbon(uv, -0.32, -0.06, 2.95, 3.85, 0.13, 0.110,  8.3, t);
    vec4 rPineTop  = silkRibbon(uv, -0.27,  0.04, 2.20, 5.10, 0.12, 0.092, 12.1, t);
    vec4 rTinsel   = silkRibbon(uv, -0.31, -0.05, 3.30, 1.25, 0.14, 0.032, 16.5, t);

    float weave = (hashS(floor(gl_FragCoord.xy) + 23.1) - 0.5) * 0.14;

    // ---- Dark cut ----
    vec3 night = holidayNightBase(uv);
    float stars = holidayStars(1.0);
    night += u_star * stars * 0.34 * u_stars;

    float ribbonBand = clamp(rPineBack.x + rCrimson.x + rGold.x + rPineTop.x, 0.0, 1.0);
    float softWash = gauss((rot2(-0.31) * uv).y / 0.42);
    night += mixo(cPine, cCrimson, 0.45) * softWash * 0.12;

    vec3 col = vec3(0.0);
    col += mixo(cPine * 0.52, cPine, 0.48 + 0.52 * rPineBack.z) * (rPineBack.x * 0.28 + rPineBack.y * 0.32);
    col += mixo(cCrimson * 0.68, mixo(cCrimson, cGold, 0.22), rCrimson.z) * (rCrimson.x * 0.52 + rCrimson.y * 0.68);
    col += mixo(cGold * 0.64, cWarmHi, rGold.z * 0.78 + rGold.w * 0.40) * (rGold.x * 0.42 + rGold.y * 0.62);
    col += mixo(cPine, cWarmHi, rPineTop.z * 0.42) * (rPineTop.x * 0.26 + rPineTop.y * 0.38);
    col += cWarmHi * (rTinsel.x * 0.50 + rTinsel.y * 0.88 + rTinsel.w * 0.42);

    col *= 1.0 + weave * ribbonBand;

    float sparkle = starLayer(uv + vec2(0.17, -0.09) + u_seed, 52.0, 0.075, 340.0, u_live);
    float bokehSpark = length(bokehField(uv, 5.8, 0.24, 0.06, 0.16, 0.05, 0.26, vec2(4.2, 9.1),
                                         vec3(1.0), vec3(1.0), vec3(1.0), 0.5, 0.3));
    vec3 glints = cWarmHi * sparkle * (0.28 + 1.25 * ribbonBand)
                + mixo(cGold, cCrimson, 0.32) * bokehSpark * softWash * 0.11;

    night += grey(col, u_desat * 0.38) * u_gain + glints;

    vec3 emit = cCrimson * rCrimson.y * 0.18
              + cWarmHi * (rGold.y * 0.20 + rTinsel.y * 0.30 + rGold.w * 0.14)
              + cWarmHi * sparkle * ribbonBand * 0.36;
    nightN = night;
    emitN = min(emit, cWarmHi * 0.85 + 0.05);

    // ---- Light cut: rich sheer holiday organza ribbons on warm parchment ----
    dawnN = vec3(0.0);
    if (wantDawn) {
        vec3 p = dawnBase;
        p = mixo(p, mixo(cGold, vec3(1.0), 0.70), softWash * 0.20);

        vec3 pineTint = mixo(cPine, vec3(1.0), 0.16 + 0.20 * u_wash);
        vec3 crimTint = mixo(cCrimson, vec3(1.0), 0.14 + 0.20 * u_wash);
        vec3 goldTint = mixo(cGold, vec3(1.0), 0.20 + 0.20 * u_wash);
        vec3 tinselHi = mixo(cGold, vec3(1.0), 0.58);

        p = mixo(p, pineTint, clamp(rPineBack.x * 0.48 + rPineBack.y * 0.26, 0.0, 0.74));
        p = mixo(p, crimTint, clamp(rCrimson.x * 0.58 + rCrimson.y * 0.32, 0.0, 0.80));
        p = mixo(p, goldTint, clamp(rGold.x * 0.52 + rGold.y * 0.28, 0.0, 0.74));
        p = mixo(p, mixo(cPine, vec3(1.0), 0.30), clamp(rPineTop.x * 0.38 + rPineTop.y * 0.22, 0.0, 0.60));
        p = mixo(p, tinselHi, clamp(rTinsel.x * 0.52 + rTinsel.y * 0.38, 0.0, 0.75));

        float hi = clamp(rCrimson.z * 0.40 + rGold.z * 0.50 + rTinsel.y * 0.48 + rGold.w * 0.30, 0.0, 0.78);
        p = mixo(p, vec3(1.0), hi * 0.64);
        p = mixo(p, vec3(1.0), clamp(sparkle * ribbonBand * 0.58 + bokehSpark * softWash * 0.12, 0.0, 0.68));
        p *= 1.0 + weave * 0.18 * ribbonBand;
        dawnN = p;
    }
}
