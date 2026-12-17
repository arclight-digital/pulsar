// holiday/tinsel.glsl -- Tinsel (u_look 1): sweeping 3D-twisting holiday satin
// ribbons with fine wired-gold piping, directional silk twill sheen, and a
// shimmering braided gold tinsel strand over dark winter night or warm sunlit
// organza parchment.

// One 3D-twisting satin ribbon evaluated along diagonal coordinate s.
// Returns vec4(bodyAlpha, goldPipingEdge, specularSheen, satinWeave).
vec4 silkRibbon(vec2 p, float angle, float yOff, float freq, float phase,
                float amp, float baseW, float driftSeed, float t) {
    vec2 q = rot2(angle) * p;
    float s = q.x;
    float warp = (fbm3n(vec2(s * 0.85 + driftSeed, t * 0.02 + driftSeed * 1.7)) - 0.5) * 0.13;
    float spine = yOff + amp * sin(s * freq + phase + t * 0.03)
                + amp * 0.34 * cos(s * freq * 1.75 - phase * 0.6) + warp;
    float d = q.y - spine;

    float twist = sin(s * (freq * 0.78) + phase * 1.3 + 0.5);
    float w = baseW * (0.24 + 0.76 * sqrt(twist * twist + 0.04));
    float u = d / max(w, 1e-4);
    float au = abs(u);
    if (au > 1.7) return vec4(0.0);

    // Smooth cylindrical satin fold profile across ribbon width
    float cyl = sqrt(max(1.0 - min(au, 1.0) * min(au, 1.0), 0.0));
    float body = smoothstep(1.04, 0.84, au) * (0.44 + 0.56 * cyl);
    // Crisp wired-gold metallic edge piping (pixel-width floor prevents sub-pixel aliasing on narrow twists)
    float edgeSigma = max(0.065, 1.25 / (u_resolution.y * max(w, 1e-4)));
    float edge = gauss((au - 0.93) / edgeSigma) * smoothstep(1.14 + edgeSigma, 0.96, au);
    // Moving specular satin fold highlight + twist-crest sheen
    float sheen = pow(max(1.0 - abs(u - 0.24 * twist), 0.0), 7.5) * smoothstep(1.04, 0.72, au);
    float twistPeak = gauss(twist / 0.36) * smoothstep(1.05, 0.40, au);
    // Directional woven silk-twill micro-sheen (attenuated on narrow strands to prevent aliasing)
    float twill = 0.5 + 0.5 * sin((s * 68.0 + u * 16.0) + driftSeed * 4.0);
    float shimmer = (twill - 0.5) * 0.08 * smoothstep(0.025, 0.085, w) + twistPeak * 0.42;
    return vec4(body, edge, sheen, shimmer);
}

void tinsel(vec2 uv, out vec3 nightN, out vec3 dawnN, out vec3 emitN) {
    float t = u_time * u_live;
    vec3 cCrimson = mixo(u_c1, vec3(0.84, 0.11, 0.19), 0.42);
    vec3 cCrimsonDeep = mixo(cCrimson, vec3(0.18, 0.02, 0.04), 0.55);
    vec3 cPine = u_c2;
    vec3 cPineDeep = mixo(cPine, vec3(0.04, 0.14, 0.09), 0.50);
    vec3 cGold = mixo(u_c3, vec3(0.98, 0.80, 0.38), 0.36);
    vec3 cWarmHi = mixo(cGold, u_star, 0.46);

    vec4 rPineBack = silkRibbon(uv, -0.34, -0.10, 2.35, 0.65, 0.14, 0.155,  1.2, t);
    vec4 rCrimson  = silkRibbon(uv, -0.30, -0.02, 2.65, 2.15, 0.16, 0.135,  4.7, t);
    vec4 rGold     = silkRibbon(uv, -0.32, -0.06, 2.95, 3.85, 0.13, 0.108,  8.3, t);
    vec4 rPineTop  = silkRibbon(uv, -0.27,  0.04, 2.20, 5.10, 0.12, 0.090, 12.1, t);
    vec4 rTinsel   = silkRibbon(uv, -0.31, -0.05, 3.30, 1.25, 0.14, 0.026, 16.5, t);

    // ---- Dark cut: rich velvet-satin ribbons with wired gold piping ----
    vec3 night = holidayNightBase(uv);
    float stars = holidayStars(1.0);
    night += u_star * stars * 0.34 * u_stars;

    float ribbonBand = clamp(rPineBack.x + rCrimson.x + rGold.x + rPineTop.x, 0.0, 1.0);
    float softWash = gauss((rot2(-0.31) * uv).y / 0.42);
    night += mixo(cPine, cCrimson, 0.46) * softWash * 0.13;

    vec3 col = vec3(0.0);
    // Deep pine back ribbon with subtle golden-emerald edge
    col += mixo(cPineDeep, cPine, clamp(0.45 + 0.55 * rPineBack.z + rPineBack.w * 0.4, 0.0, 1.0)) * (rPineBack.x * 0.34)
         + mixo(cPine, cGold, 0.42) * (rPineBack.y * 0.34);
    // Hero velvet-ruby crimson ribbon with crisp metallic gold wired piping
    col += mixo(cCrimsonDeep, mixo(cCrimson, cGold, 0.18), clamp(0.32 + 0.68 * rCrimson.z + rCrimson.w * 0.45, 0.0, 1.0)) * (rCrimson.x * 0.64)
         + mixo(cGold, cWarmHi, 0.45) * (rCrimson.y * 0.68);
    // Luminous spun champagne-gold satin ribbon
    col += mixo(cGold * 0.58, cWarmHi, clamp(0.28 + 0.72 * rGold.z + rGold.w * 0.55, 0.0, 1.0)) * (rGold.x * 0.44)
         + cWarmHi * (rGold.y * 0.64);
    // Sheer emerald top accent ribbon with delicate champagne edge
    col += mixo(cPine * 0.85, cWarmHi, clamp(rPineTop.z * 0.44 + rPineTop.w * 0.3, 0.0, 1.0)) * (rPineTop.x * 0.28)
         + mixo(cPine, cWarmHi, 0.55) * (rPineTop.y * 0.40);
    // Fine sparkling braided-gold foreground tinsel filament
    col += mixo(cGold, cWarmHi, clamp(0.45 + rTinsel.w * 0.8, 0.0, 1.0)) * (rTinsel.x * 0.46 + rTinsel.y * 0.86);

    // Pinpoint optical diffraction glints concentrated along the ribbons & tinsel
    float sparkle = starLayer(uv + vec2(0.17, -0.09) + u_seed, 48.0, 0.072, 320.0, u_live);
    float fineGlint = starLayer(uv + vec2(-0.31, 0.24) + u_seed, 84.0, 0.055, 420.0, u_live);
    float bokehSpark = length(bokehField(uv, 5.6, 0.22, 0.06, 0.15, 0.055, 0.16, vec2(4.2, 9.1),
                                         vec3(1.0), vec3(1.0), vec3(1.0), 0.5, 0.3));
    float tinselMask = clamp(rTinsel.x * 1.4 + rTinsel.y + rGold.y * 0.7 + rCrimson.y * 0.6, 0.0, 1.2);
    vec3 glints = cWarmHi * (sparkle * (0.24 + 1.15 * ribbonBand + 0.80 * tinselMask) + fineGlint * 0.75 * tinselMask)
                + mixo(cGold, cCrimson, 0.30) * bokehSpark * softWash * 0.10;

    night += grey(col, u_desat * 0.34) * u_gain + glints;

    vec3 emit = cCrimson * rCrimson.y * 0.16
              + cWarmHi * (rCrimson.y * 0.14 + rGold.y * 0.22 + rTinsel.y * 0.34 + max(rGold.w, 0.0) * 0.16)
              + cWarmHi * (sparkle * ribbonBand * 0.38 + fineGlint * tinselMask * 0.30);
    nightN = night;
    emitN = min(emit, cWarmHi * 0.88 + 0.05);

    // ---- Light cut: layered sheer holiday organza ribbons with gold piping on warm parchment ----
    dawnN = vec3(0.0);
    if (wantDawn) {
        vec3 p = dawnBase;
        p = mixo(p, mixo(cGold, vec3(1.0), 0.72), softWash * 0.22);

        vec3 pineTint = mixo(cPine, vec3(1.0), 0.14 + 0.18 * u_wash);
        vec3 crimTint = mixo(cCrimson, vec3(1.0), 0.12 + 0.18 * u_wash);
        vec3 goldTint = mixo(cGold, vec3(1.0), 0.18 + 0.18 * u_wash);
        vec3 goldEdge = mixo(cGold, vec3(0.84, 0.60, 0.12), 0.38);
        vec3 tinselHi = mixo(cGold, vec3(1.0), 0.52);

        p = mixo(p, pineTint, clamp(rPineBack.x * 0.52 + rPineBack.y * 0.22, 0.0, 0.76));
        p = mixo(p, crimTint, clamp(rCrimson.x * 0.62 + rCrimson.y * 0.18, 0.0, 0.82));
        p = mixo(p, goldEdge, clamp(rCrimson.y * 0.48, 0.0, 0.65));
        p = mixo(p, goldTint, clamp(rGold.x * 0.54 + rGold.y * 0.30, 0.0, 0.76));
        p = mixo(p, mixo(cPine, vec3(1.0), 0.26), clamp(rPineTop.x * 0.42 + rPineTop.y * 0.20, 0.0, 0.64));
        p = mixo(p, tinselHi, clamp(rTinsel.x * 0.50 + rTinsel.y * 0.44, 0.0, 0.78));

        // Subtle satin fold highlights & crisp sunlit diffraction sparkles
        float hi = clamp(rCrimson.z * 0.38 + rGold.z * 0.48 + rTinsel.y * 0.52 + max(rGold.w, 0.0) * 0.28, 0.0, 0.76);
        p = mixo(p, vec3(1.0), hi * 0.64);
        p = mixo(p, vec3(1.0), clamp(sparkle * (ribbonBand * 0.56 + tinselMask * 0.35) + fineGlint * tinselMask * 0.45 + bokehSpark * softWash * 0.10, 0.0, 0.72));
        dawnN = p;
    }
}
