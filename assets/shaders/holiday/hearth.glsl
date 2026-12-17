// holiday/hearth.glsl -- Hearth (u_look 2): lush cascading out-of-focus
// fast-lens holiday bokeh orbs in warm gold, holly ruby, and evergreen pine
// with realistic aperture ring-rim highlights and soft frosted-glass corners.

void hearth(vec2 uv, out vec3 nightN, out vec3 dawnN, out vec3 emitN) {
    float t = u_time * u_live;
    vec3 cCrimson = mixo(u_c1, vec3(0.84, 0.14, 0.22), 0.35);
    vec3 cPine = u_c2;
    vec3 cGold = u_c3;
    vec3 cFrost = mixo(u_c4, u_star, 0.45);
    vec3 cWarmHi = mixo(cGold, u_star, 0.38);

    // Sweeping bokeh cascade rising from lower-left through lower-center,
    // calming smoothly toward the top bar and top-right quick settings corner.
    vec2 diag = rot2(0.24) * (uv - vec2(-0.18, -0.18));
    float cascade = gauss(diag.y / 0.46) * smoothstep(0.55, -0.35, uv.y * 0.7 + uv.x * 0.35);
    float bokehEnv = clamp(0.18 + 0.95 * cascade, 0.0, 1.0) * smoothstep(0.48, 0.02, uv.y);

    // Four depth-of-field bokeh planes: giant ambient blooms -> lush mid discs
    // -> crisp foreground aperture rings -> bright fairy-light sparks
    vec3 farBokeh = bokehField(uv + vec2(0.010 * t, 0.0), 2.0, 0.62, 0.26, 0.48, 0.13, 0.14, vec2(2.3, 5.1),
                               cGold, cCrimson, cPine, 0.46, 0.34);
    vec3 midABokeh = bokehField(uv + vec2(-0.007 * t, 0.0), 3.4, 0.56, 0.16, 0.34, 0.042, 0.44, vec2(8.7, -3.2),
                                cWarmHi, cCrimson, cPine, 0.48, 0.34);
    vec3 midBBokeh = bokehField(uv + vec2(0.006 * t, 0.0), 5.2, 0.48, 0.11, 0.24, 0.024, 0.58, vec2(-5.4, 7.6),
                                cGold, cCrimson, cFrost, 0.54, 0.32);
    vec3 nearBokeh = bokehField(uv + vec2(-0.004 * t, 0.0), 8.6, 0.34, 0.06, 0.14, 0.015, 0.62, vec2(14.1, 2.8),
                                cWarmHi, mixo(cCrimson, cGold, 0.28), cPine, 0.62, 0.26);

    // Subtle frosted-glass edge mist at the cold lower-left and bottom corners
    float aspect = u_resolution.x / u_resolution.y;
    vec2 edge = abs(uv) / vec2(0.5 * aspect, 0.5);
    float corner = smoothstep(0.72, 1.24, length(edge * vec2(0.90, 1.05)));
    float trCalm = 1.0 - smoothstep(0.0, 0.55, uv.x) * smoothstep(-0.05, 0.48, uv.y);
    float frostMist = corner * trCalm * (0.45 + 0.55 * fbm3n(uv * 7.5 + 2.3));
    float frostSpark = starLayer(uv + vec2(11.3, 4.7), 62.0, 0.09, 360.0, u_live) * frostMist;

    // ---- Dark cut ----
    vec3 night = holidayNightBase(uv);
    float hearthGlow = gauss(length((uv - vec2(-0.40, -0.32)) * vec2(0.70, 1.05)) / 0.78);
    float pineGlow = gauss(length((uv - vec2(0.24, -0.24)) * vec2(0.75, 1.0)) / 0.78);
    night += mixo(cCrimson, cGold, 0.38) * hearthGlow * 0.22;
    night += cPine * pineGlow * 0.12;

    vec3 bokehSum = farBokeh * 0.24 + midABokeh * 0.32 + midBBokeh * 0.28 + nearBokeh * 0.24;
    night += grey(bokehSum, u_desat * 0.28) * bokehEnv * u_gain;

    float stars = holidayStars(2.0);
    night += u_star * stars * 0.30 * u_stars * smoothstep(-0.18, 0.34, uv.y);

    // Subtle icy breath and pinpoint frost glints at the cold outer glass edge
    vec3 frostCol = mixo(cFrost, cWarmHi, clamp(hearthGlow * 0.60, 0.0, 0.55));
    night += frostCol * (frostMist * 0.065 + frostSpark * 0.42);

    vec3 emit = (midABokeh * 0.14 + midBBokeh * 0.18 + nearBokeh * 0.24) * bokehEnv
              + frostCol * frostSpark * 0.22;
    nightN = night;
    emitN = min(emit, cWarmHi * 0.88 + 0.05);

    // ---- Light cut: sunlit watercolor bokeh orbs over warm winter parchment ----
    dawnN = vec3(0.0);
    if (wantDawn) {
        vec3 p = dawnBase;
        p = mixo(p, mixo(cGold, vec3(1.0), 0.65), hearthGlow * 0.28);
        p = mixo(p, mixo(cPine, vec3(1.0), 0.74), pineGlow * 0.18);

        // Rich translucent watercolor bokeh layers tinted against parchment
        vec3 cGoldL = mixo(cGold, vec3(0.86, 0.58, 0.10), 0.35);
        vec3 cCrimL = mixo(cCrimson, vec3(0.74, 0.12, 0.22), 0.35);
        vec3 cPineL = mixo(cPine, vec3(0.10, 0.44, 0.24), 0.35);

        vec3 fL = bokehField(uv + vec2(0.010 * t, 0.0), 2.0, 0.62, 0.26, 0.48, 0.13, 0.14, vec2(2.3, 5.1),
                             cGoldL, cCrimL, cPineL, 0.46, 0.34);
        vec3 mAL = bokehField(uv + vec2(-0.007 * t, 0.0), 3.4, 0.56, 0.16, 0.34, 0.044, 0.45, vec2(8.7, -3.2),
                              cGoldL, cCrimL, cPineL, 0.48, 0.34);
        vec3 mBL = bokehField(uv + vec2(0.006 * t, 0.0), 5.2, 0.48, 0.11, 0.24, 0.026, 0.56, vec2(-5.4, 7.6),
                              cGoldL, cCrimL, cPineL, 0.54, 0.32);

        float wF = clamp(length(fL) * 0.44 * bokehEnv, 0.0, 0.48);
        if (wF > 0.001) p = mixo(p, mixo(fL / max(length(fL), 1e-4), vec3(1.0), 0.24), wF);

        float wA = clamp(length(mAL) * 0.54 * bokehEnv, 0.0, 0.60);
        if (wA > 0.001) p = mixo(p, mixo(mAL / max(length(mAL), 1e-4), vec3(1.0), 0.14), wA);

        float wB = clamp(length(mBL) * 0.56 * bokehEnv, 0.0, 0.62);
        if (wB > 0.001) p = mixo(p, mixo(mBL / max(length(mBL), 1e-4), vec3(1.0), 0.12), wB);

        // Bright sunlit pearlescent foreground bokeh sparkles and frosty edge breath
        float wN = clamp(length(nearBokeh) * 0.40 * bokehEnv, 0.0, 0.58);
        p = mixo(p, vec3(1.0), wN * 0.72);
        p = mixo(p, vec3(1.0), clamp(frostMist * 0.22 + frostSpark * 0.55, 0.0, 0.65));
        dawnN = p;
    }
}
