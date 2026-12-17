// holiday/hearth.glsl -- Hearth (u_look 2): lush photographic 50mm fast-lens
// holiday bokeh cascading across the frame from a glowing fireplace hearth and
// out-of-focus Christmas tree lights, with subtle cat's-eye optical vignetting,
// soft frosted corners, and a warm sunlit winter-morning light cut.

// Fast-lens optical bokeh plane with soft feathered falloff, subtle spherical-
// aberration rim (never harsh soap-bubble rings), warm incandescent centers,
// and gentle cat's-eye mechanical vignetting toward the frame edges.
vec3 opticalBokeh(vec2 p, float scale, float density, float minR, float maxR,
                  float feather, float rimAmt, float clusterWeight, vec2 seedOff,
                  vec3 colA, vec3 colB, vec3 colC, float wA, float wB) {
    vec2 g = p * scale + seedOff;
    vec2 id0 = floor(g);
    vec2 f0 = fract(g);
    float pr = length(p);
    vec2 rDir = pr > 1e-4 ? p / pr : vec2(1.0, 0.0);
    float catAmt = smoothstep(0.34, 0.95, pr) * 0.20;

    vec3 acc = vec3(0.0);
    for (int j = -1; j <= 1; j++) {
        for (int i = -1; i <= 1; i++) {
            vec2 cell = id0 + vec2(float(i), float(j));
            vec2 cellUV = (cell + 0.5 - seedOff) / scale;
            // Generous diagonal cascade rising from lower-left through center-left to lower-right
            vec2 cd = rot2(0.28) * (cellUV - vec2(-0.12, -0.06));
            float band = exp(-cd.y * cd.y / 0.24) * smoothstep(0.62, -0.25, cellUV.y);
            float localDensity = density * mix(0.55, 1.35, band * clusterWeight + (1.0 - clusterWeight) * 0.5);
            float h0 = hash(cell + seedOff * 0.37);
            if (h0 < 1.0 - clamp(localDensity, 0.0, 0.94)) continue;

            vec2 jitter = vec2(hash(cell + vec2(12.7, 4.1)), hash(cell + vec2(29.3, 19.7)));
            vec2 off = vec2(float(i), float(j)) + 0.12 + 0.76 * jitter - f0;
            vec2 offCat = off + rDir * (dot(off, rDir) * catAmt);
            float d = length(offCat);
            float rad = mix(minR, maxR, pow(hash(cell + vec2(5.3, 41.2)), 1.15));
            if (d > rad + feather * 2.4) continue;

            float rn = d / max(rad, 1e-4);
            float disc = smoothstep(rad + feather, rad - feather, d);
            float coreGlow = exp(-rn * rn * 2.0) * 0.44;
            float softRim = gauss((rn - 0.84) / max(0.16, feather / max(rad, 1e-4))) * rimAmt;
            float body = disc * (0.60 + coreGlow) + softRim * smoothstep(rad + feather, rad * 0.55, d);

            float bright = 0.42 + 0.58 * pow(hash(cell + vec2(71.1, 13.7)), 0.82);
            float pick = hash(cell + vec2(91.7, 3.3));
            vec3 c = pick < wA ? colA : (pick < wA + wB ? colB : colC);
            vec3 cLit = mixo(c, mixo(colA, vec3(1.0), 0.72), clamp(coreGlow * bright * 0.58, 0.0, 0.44));
            acc += cLit * body * bright;
        }
    }
    return acc;
}

void hearth(vec2 uv, out vec3 nightN, out vec3 dawnN, out vec3 emitN) {
    float t = u_time * u_live;
    vec3 cCrimson = mixo(u_c1, vec3(0.84, 0.12, 0.20), 0.42);
    vec3 cPine = u_c2;
    vec3 cGold = mixo(u_c3, vec3(1.0, 0.80, 0.38), 0.35);
    vec3 cAmber = mixo(cGold, vec3(1.0, 0.58, 0.18), 0.38);
    vec3 cFrost = mixo(u_c4, u_star, 0.48);
    vec3 cWarmHi = mixo(cGold, u_star, 0.42);

    // Rich diagonal bokeh envelope rising comfortably into the mid-left while
    // keeping the top bar and top-right Quick Settings corner serene.
    vec2 diag = rot2(0.28) * (uv - vec2(-0.14, -0.06));
    float cascade = gauss(diag.y / 0.54) * smoothstep(0.68, -0.32, uv.y * 0.65 + uv.x * 0.38);
    float trFade = 1.0 - smoothstep(0.18, 0.68, uv.x) * smoothstep(0.08, 0.46, uv.y) * 0.75;
    float bokehEnv = clamp(0.24 + 0.92 * cascade, 0.0, 1.0) * smoothstep(0.50, 0.16, uv.y) * trFade;

    // Four fast-lens optical planes: giant velvety blooms -> lush mid-far orbs
    // -> warm glowing mid-near clusters -> crisp near-focus fairy sparks
    vec3 farBloom = opticalBokeh(uv + vec2(0.008 * t, 0.0), 1.9, 0.66, 0.28, 0.50, 0.15, 0.06, 0.72,
                                 vec2(2.1, 4.9), cAmber, cCrimson, cPine, 0.52, 0.30);
    vec3 midFar   = opticalBokeh(uv + vec2(-0.006 * t, 0.0), 3.2, 0.64, 0.15, 0.31, 0.050, 0.18, 0.78,
                                 vec2(8.3, -2.9), cGold, cCrimson, cPine, 0.54, 0.28);
    vec3 midNear  = opticalBokeh(uv + vec2(0.005 * t, 0.0), 5.2, 0.58, 0.09, 0.20, 0.026, 0.24, 0.82,
                                 vec2(-4.8, 7.2), cWarmHi, cCrimson, cPine, 0.56, 0.26);
    vec3 nearSpk  = opticalBokeh(uv + vec2(-0.004 * t, 0.0), 9.0, 0.44, 0.045, 0.105, 0.015, 0.20, 0.80,
                                 vec2(13.7, 2.4), cWarmHi, cAmber, cFrost, 0.66, 0.22);

    // Subtle frosty window-edge breath at the far cold bottom-left corner
    float aspect = u_resolution.x / u_resolution.y;
    vec2 edge = abs(uv) / vec2(0.5 * aspect, 0.5);
    float corner = smoothstep(0.76, 1.26, length(edge * vec2(0.88, 1.05)));
    float trCalm = 1.0 - smoothstep(-0.05, 0.52, uv.x) * smoothstep(-0.10, 0.46, uv.y);
    float frostMist = corner * trCalm * (0.45 + 0.55 * fbm3n(uv * 8.0 + 2.3));
    float frostSpark = starLayer(uv + vec2(11.3, 4.7), 64.0, 0.085, 360.0, u_live) * frostMist;

    // ---- Dark cut: cozy candlelit hearth & lush out-of-focus holiday tree bokeh ----
    vec3 night = holidayNightBase(uv);
    float hearthGlow = gauss(length((uv - vec2(-0.40, -0.26)) * vec2(0.64, 0.96)) / 0.82);
    float treeGlow = gauss(length((uv - vec2(0.28, -0.22)) * vec2(0.72, 0.98)) / 0.78);
    night += mixo(cCrimson, cAmber, 0.50) * hearthGlow * 0.26;
    night += mixo(cPine, cGold, 0.28) * treeGlow * 0.15;

    vec3 bokehSum = farBloom * 0.28 + midFar * 0.36 + midNear * 0.34 + nearSpk * 0.30;
    night += grey(bokehSum, u_desat * 0.22) * bokehEnv * u_gain;

    float stars = holidayStars(2.0);
    night += u_star * stars * 0.32 * u_stars * smoothstep(-0.08, 0.36, uv.y);

    vec3 frostCol = mixo(cFrost, cWarmHi, clamp(hearthGlow * 0.55, 0.0, 0.50));
    night += frostCol * (frostMist * 0.055 + frostSpark * 0.38);

    vec3 emit = (midFar * 0.18 + midNear * 0.26 + nearSpk * 0.32) * bokehEnv
              + frostCol * frostSpark * 0.20;
    nightN = night;
    emitN = min(emit, cWarmHi * 0.90 + 0.05);

    // ---- Light cut: sunlit winter-morning hearth light & lush luminous watercolor bokeh ----
    dawnN = vec3(0.0);
    if (wantDawn) {
        vec3 p = dawnBase;
        // Soft winter-morning diagonal sunbeam warming the parchment
        vec2 beamQ = rot2(0.36) * (uv - vec2(-0.18, 0.02));
        float sunBeam = gauss(beamQ.y / 0.44) * smoothstep(0.70, -0.55, beamQ.x) * 0.30;
        p = mixo(p, mixo(cGold, vec3(1.0), 0.64), clamp(hearthGlow * 0.30 + sunBeam, 0.0, 0.46));
        p = mixo(p, mixo(cPine, vec3(1.0), 0.74), treeGlow * 0.20);

        // Rich velvety translucent watercolor bokeh (soft optical edges, zero harsh rings!)
        vec3 cHoneyL = mixo(cGold, vec3(0.86, 0.58, 0.12), 0.44);
        vec3 cBerryL = mixo(cCrimson, vec3(0.76, 0.14, 0.22), 0.40);
        vec3 cSageL  = mixo(cPine, vec3(0.14, 0.46, 0.26), 0.42);

        vec3 fL = opticalBokeh(uv + vec2(0.008 * t, 0.0), 1.9, 0.66, 0.28, 0.48, 0.17, 0.03, 0.72,
                               vec2(2.1, 4.9), cHoneyL, cBerryL, cSageL, 0.52, 0.30);
        vec3 mFL = opticalBokeh(uv + vec2(-0.006 * t, 0.0), 3.2, 0.62, 0.15, 0.30, 0.072, 0.08, 0.78,
                                vec2(8.3, -2.9), cHoneyL, cBerryL, cSageL, 0.54, 0.28);
        vec3 mNL = opticalBokeh(uv + vec2(0.005 * t, 0.0), 5.2, 0.56, 0.09, 0.19, 0.042, 0.11, 0.82,
                                vec2(-4.8, 7.2), cHoneyL, cBerryL, cSageL, 0.58, 0.24);

        float wF = clamp(length(fL) * 0.48 * bokehEnv, 0.0, 0.50);
        if (wF > 0.001) p = mixo(p, mixo(fL / max(length(fL), 1e-4), vec3(1.0), 0.28), wF);

        float wMF = clamp(length(mFL) * 0.62 * bokehEnv, 0.0, 0.60);
        if (wMF > 0.001) p = mixo(p, mixo(mFL / max(length(mFL), 1e-4), vec3(1.0), 0.14), wMF);

        float wMN = clamp(length(mNL) * 0.64 * bokehEnv, 0.0, 0.62);
        if (wMN > 0.001) p = mixo(p, mixo(mNL / max(length(mNL), 1e-4), vec3(1.0), 0.10), wMN);

        // Luminous pearlescent sunlit foreground bokeh sparkles + frosty glass glints
        float wN = clamp(length(nearSpk) * 0.50 * bokehEnv, 0.0, 0.66);
        p = mixo(p, mixo(vec3(1.0), cHoneyL, 0.14), wN * 0.80);
        p = mixo(p, vec3(1.0), clamp(frostMist * 0.20 + frostSpark * 0.55, 0.0, 0.62));
        dawnN = p;
    }
}
