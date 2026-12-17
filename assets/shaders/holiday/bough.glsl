// holiday/bough.glsl -- Bough (u_look 0): lush layered evergreen spruce boughs
// framing the lower-right, warmed by draped fairy lights, glossy holly berry
// clusters, blown-glass ornaments with gold crowns, and gentle snowfall. The
// light cut renders frosted pine boughs and cranberry berries over warm winter
// parchment.

// One curved evergreen sprig with interlocking multi-scale pine needles.
// Returns vec4(alpha, needleTipLight, snowCap, twigMask).
vec4 pineSprig(vec2 p, vec2 root, vec2 tip, float bend, float halfW, float density, float seed) {
    vec2 axis = tip - root;
    float L = length(axis);
    vec2 dir = axis / max(L, 1e-5);
    vec2 perp = vec2(-dir.y, dir.x);
    vec2 d = p - root;
    float x = dot(d, dir);
    float u = x / L;
    if (u < -0.10 || u > 1.18) return vec4(0.0);
    float arch = bend * u * (1.0 - 0.30 * u);
    float v = dot(d, perp) - arch;
    if (abs(v) > halfW * 1.75) return vec4(0.0);

    // Organic spruce silhouette: lush through base/mid, tapering gently to tip
    float env = smoothstep(-0.06, 0.14, u) * smoothstep(1.12, 0.08, u);
    float localW = halfW * (0.24 + 0.92 * pow(max(env, 0.0), 0.65));

    // Inner woody stem hidden inside the dense needle core
    float twigW = 0.0036 * mix(1.25, 0.25, clamp(u, 0.0, 1.0));
    float twig = smoothstep(twigW + 0.0020, twigW * 0.30, abs(v))
               * smoothstep(-0.02, 0.06, u) * smoothstep(0.96, 0.80, u);

    // Dense central foliage cushion around the stem so sprigs read full & lush
    float coreW = localW * 0.34;
    float coreNoise = fbm3n(vec2(u * 16.0 + seed, v * 45.0));
    float core = smoothstep(coreW * (0.85 + 0.45 * coreNoise), coreW * 0.20, abs(v))
               * smoothstep(-0.02, 0.10, u) * smoothstep(1.02, 0.84, u);

    float av = abs(v);
    float sideSign = v >= 0.0 ? 1.0 : -1.0;
    float jitter = (vnoise(vec2(u * 13.0 + seed, sideSign * 4.3 + seed)) - 0.5) * 0.55;

    // Three staggered angled pine-needle strata for rich botanical texture
    float kA = density * 1.10 / max(L, 0.05);
    float cA = u * density - av * kA + jitter;
    float idA = floor(cA);
    float lenA = localW * (0.68 + 0.48 * hash(vec2(idA, seed + sideSign * 7.1)));
    float nA = smoothstep(0.40, 0.07, abs(fract(cA) - 0.5))
             * smoothstep(lenA + 0.004, lenA * 0.42, av)
             * smoothstep(-0.02, 0.08, u) * smoothstep(1.08, 0.90, u);

    float kB = density * 0.84 / max(L, 0.05);
    float cB = u * (density * 0.82) - av * kB + 0.41 - jitter * 0.65;
    float idB = floor(cB);
    float lenB = localW * (0.56 + 0.54 * hash(vec2(idB + 23.0, seed * 1.7 - sideSign * 5.3)));
    float nB = smoothstep(0.42, 0.09, abs(fract(cB) - 0.5))
             * smoothstep(lenB + 0.004, lenB * 0.36, av)
             * smoothstep(0.0, 0.10, u) * smoothstep(1.06, 0.86, u);

    float kC = density * 1.42 / max(L, 0.05);
    float cC = u * (density * 1.18) - av * kC + 0.19 + jitter * 0.45;
    float idC = floor(cC);
    float lenC = localW * (0.48 + 0.44 * hash(vec2(idC + 51.0, seed * 2.3 + sideSign * 2.9)));
    float nC = smoothstep(0.34, 0.06, abs(fract(cC) - 0.5))
             * smoothstep(lenC + 0.003, lenC * 0.35, av)
             * smoothstep(0.02, 0.14, u) * smoothstep(1.04, 0.88, u);

    // Radiating needle crown at the sprig tip
    vec2 td = vec2(u - 0.95, v / max(L, 0.05));
    float tr = length(td);
    float tang = atan(td.y, td.x);
    float tuft = smoothstep(0.44, 0.09, abs(fract(tang * 6.0 + seed) - 0.5))
               * smoothstep(localW / max(L, 0.05) * 1.50, 0.008, tr)
               * smoothstep(1.38, 0.12, abs(tang));

    float needles = clamp(max(max(nA, nB * 0.94), max(nC * 0.82, tuft * 0.92)), 0.0, 1.0);
    float alpha = clamp(max(max(needles, core * 0.88), twig), 0.0, 1.0);
    float tipLit = clamp(av / max(localW, 1e-4) * 0.72 + 0.28 * hash(vec2(idA, seed + 3.1)), 0.0, 1.0);
    // Soft snow resting along the upward-facing needle crest
    float sideUp = dot(perp * sideSign, vec2(0.0, 1.0));
    float snN = fbm3n(p * 16.0 + vec2(seed * 3.1, seed * 1.7));
    float snow = alpha * smoothstep(-0.08, 0.55, sideUp)
               * smoothstep(0.08, 0.72, av / max(localW, 1e-4))
               * smoothstep(0.32, 0.68, snN);
    return vec4(alpha, tipLit, snow, twig * (1.0 - needles * 0.65));
}

void addSprig(vec2 p, vec2 root, vec2 tip, float bend, float halfW, float density, float seed,
              float depthTint, inout float mask, inout float shade, inout float snow, inout float twig) {
    vec4 s = pineSprig(p, root, tip, bend, halfW, density, seed);
    if (s.x <= 0.001) return;
    float a = s.x;
    mask = clamp(mask + a * (1.0 - mask), 0.0, 1.0);
    shade = mix(shade, mix(0.20, 0.96, s.y) * depthTint, a);
    snow = mix(snow, s.z, a);
    twig = mix(twig, s.w, a);
}

// Draped catenary garland wire sagging gently between two fairy-light bulbs.
float sdCatenary(vec2 p, vec2 a, vec2 b, float sag) {
    float md = 1e5;
    vec2 prev = a;
    for (int i = 1; i <= 8; i++) {
        float t = float(i) / 8.0;
        vec2 cur = mix(a, b, t) - vec2(0.0, sag * 4.0 * t * (1.0 - t));
        float st;
        md = min(md, sdSeg(p, prev, cur, st));
        prev = cur;
    }
    return md;
}

// Glossy deep ruby holly berry with tight specular highlight and soft shadow.
void addBerry(vec2 p, vec2 c, float rad, vec3 berryCol, vec3 deepCol, vec3 hiCol,
              inout vec3 col, inout float berryMask) {
    vec2 d = p - c;
    float dist = length(d);
    if (dist > rad * 2.2) return;
    float sh = smoothstep(rad * 1.80, rad * 0.68, length(d - vec2(0.0025, -0.0032)));
    col *= 1.0 - 0.44 * sh * (1.0 - smoothstep(rad, rad * 0.86, dist));
    float m = smoothstep(rad + 0.0016, rad - 0.0010, dist);
    if (m <= 0.001) return;
    vec2 n2 = d / max(rad, 1e-5);
    float nz = sqrt(max(1.0 - dot(n2, n2), 0.0));
    vec3 n = vec3(n2, nz);
    vec3 L = normalize(vec3(-0.36, 0.60, 0.71));
    vec3 H = normalize(L + vec3(0.0, 0.0, 1.0));
    float diff = max(dot(n, L), 0.0);
    float spec = pow(max(dot(n, H), 0.0), 56.0);
    float rim = pow(1.0 - nz, 2.8) * 0.24;
    vec3 b = mixo(deepCol, berryCol, 0.22 + 0.78 * diff) + hiCol * (spec * 0.95 + rim);
    col = mix(col, clamp(b, 0.0, 1.0), m);
    berryMask = max(berryMask, m);
}

// Blown-glass holiday bauble ornament with brushed-gold crown and curved sheen.
void addBaubleOrnament(vec2 p, vec2 center, float rad, float lightMode,
                       vec3 glassCol, vec3 deepGlass, vec3 goldCol, vec3 warmGlow,
                       inout vec3 col, inout vec3 emitAcc) {
    float tt;
    float td = sdSeg(p, center + vec2(0.0, rad * 1.15), center + vec2(0.0, rad * 2.35), tt);
    float thread = smoothstep(0.0013, 0.0004, td);
    col = mix(col, goldCol, thread * 0.72);

    vec2 lr = p - (center + vec2(0.0, rad * 1.16));
    float hring = smoothstep(0.0016, 0.0005, abs(length(lr) - rad * 0.12));
    col = mix(col, goldCol, hring * 0.85);

    vec2 d = p - center;
    float dist = length(d);
    if (dist > rad * 2.0) return;

    float dropSh = smoothstep(rad * 1.45, rad * 0.70, length(d - vec2(0.0045, -0.0055)));
    col *= 1.0 - 0.46 * dropSh * smoothstep(rad * 0.86, rad * 1.18, dist);

    vec2 capD = p - (center + vec2(0.0, rad * 0.97));
    float capX = abs(capD.x) - rad * 0.23;
    float capY = abs(capD.y) - rad * 0.12;
    float capDist = length(max(vec2(capX, capY), 0.0)) + min(max(capX, capY), 0.0);
    float capMask = smoothstep(0.0014, -0.0008, capDist);
    if (capMask > 0.001) {
        float capShade = 0.52 + 0.48 * cos(capD.x / max(rad * 0.23, 1e-4) * 1.6 - 0.5);
        vec3 capCol = mixo(goldCol * 0.52, mixo(goldCol, vec3(1.0), 0.58), capShade);
        col = mix(col, capCol, capMask);
    }

    float sphere = smoothstep(rad + 0.0015, rad - 0.0010, dist);
    if (sphere <= 0.001) return;

    vec2 n2 = d / max(rad, 1e-5);
    float nz = sqrt(max(1.0 - dot(n2, n2), 0.0));
    vec3 n = vec3(n2, nz);
    vec3 L = normalize(vec3(-0.40, 0.55, 0.73));
    vec3 H = normalize(L + vec3(0.0, 0.0, 1.0));
    float ndl = max(dot(n, L), 0.0);
    float fres = pow(1.0 - nz, 2.8);
    float spec = pow(max(dot(n, H), 0.0), 68.0);
    vec2 refP = n2 - vec2(-0.33, 0.34);
    float winRef = gauss(length(refP * vec2(1.45, 1.10)) / 0.18) * 0.52;
    // Delicate twin gold pinstripe band around the equator
    float eq = n2.y + 0.07 * sin(n2.x * 3.14159);
    float band = gauss(eq / 0.065) * 0.72 + gauss((abs(eq) - 0.115) / 0.022) * 0.45;

    vec3 body = mixo(deepGlass, glassCol, 0.22 + 0.78 * ndl);
    body = mixo(body, goldCol, clamp(band * (0.45 + 0.40 * ndl), 0.0, 0.85));
    body += mixo(warmGlow, vec3(1.0), 0.50) * (spec * 1.05 + winRef);
    body += mixo(glassCol, warmGlow, 0.48) * fres * (lightMode > 0.5 ? 0.26 : 0.52);

    col = mix(col, clamp(body, 0.0, 1.0), sphere);
    emitAcc += (mixo(glassCol, warmGlow, 0.65) * (spec * 0.22 + fres * 0.10)) * sphere;
}

void bough(vec2 uv, out vec3 nightN, out vec3 dawnN, out vec3 emitN) {
    float t = u_time * u_live;
    vec3 warmGold = mixo(u_c3, vec3(1.0, 0.84, 0.42), 0.35);
    vec3 pineMid = u_c2;
    // Deep saturated holly ruby so ornaments & berries stay jewel-crimson, not pink
    vec3 ruby = mixo(u_c1, vec3(0.76, 0.09, 0.16), 0.45);
    vec3 rubyDeep = mixo(ruby, vec3(0.14, 0.02, 0.04), 0.68);
    vec3 goldDeep = mixo(warmGold, vec3(0.28, 0.16, 0.03), 0.60);

    // ---- Midnight winter sky + subtle distant bokeh + crisp stars ----
    vec3 sky = holidayNightBase(uv);
    float stars = holidayStars(0.0);
    sky += u_star * stars * 0.46 * u_stars * smoothstep(-0.38, 0.22, uv.y);

    // Soft distant warm bokeh floating in the winter air behind the boughs
    float bokehZone = smoothstep(0.36, -0.35, uv.y) * smoothstep(-0.70, 0.55, uv.x);
    vec3 bgBokeh = bokehField(uv, 3.2, 0.38, 0.14, 0.32, 0.06, 0.30, vec2(1.9, -0.6),
                              warmGold, ruby, pineMid, 0.58, 0.28);
    sky += bgBokeh * 0.22 * bokehZone;
    // Cozy ambient evergreen-and-gold aura radiating from behind the bough cluster
    float bushHalo = gauss(length((uv - vec2(0.54, -0.26)) * vec2(0.78, 1.10)) / 0.58);
    sky += mixo(pineMid * 0.75, warmGold, 0.42) * bushHalo * 0.18;

    // Gentle snowbank tucked beneath the lower-right boughs (recedes softly on left)
    float driftH = -0.49 + 0.085 * smoothstep(-0.10, 0.62, uv.x)
                 + 0.018 * sin(uv.x * 4.5 - 0.5) + 0.008 * fbm3n(uv * 6.0 + 1.9);
    float driftMask = smoothstep(driftH + 0.008, driftH - 0.005, uv.y);

    // ---- Lush multi-layer spruce boughs anchored off the lower-right edge ----
    // Soft shadow under-canopy gives full, deep 3D conifer volume
    vec2 bc = (uv - vec2(0.64, -0.44)) * vec2(0.88, 1.15);
    float canopyNoise = fbm3n(uv * 11.0 + 3.4) * 0.10;
    float underCanopy = smoothstep(0.46 + canopyNoise, 0.16, length(bc))
                      * smoothstep(0.18, -0.30, uv.y);

    float bMask = 0.0, bShade = 0.0, bSnow = 0.0, bTwig = 0.0;

    // Deep background boughs (anchored below/right of frame so no stems dangle)
    addSprig(uv, vec2(0.76, -0.58), vec2(0.68,  0.22),  0.02, 0.115, 38.0,  1.3, 0.58, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(0.88, -0.54), vec2(0.32,  0.06), -0.06, 0.108, 36.0,  2.7, 0.55, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(0.95, -0.46), vec2(0.56,  0.14), -0.04, 0.105, 36.0,  4.1, 0.52, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(0.72, -0.58), vec2(0.08, -0.18), -0.06, 0.102, 34.0,  5.9, 0.56, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(1.02, -0.42), vec2(0.74, -0.02),  0.04, 0.108, 36.0,  6.8, 0.54, bMask, bShade, bSnow, bTwig);

    // Mid-layer sculpted sweeping boughs
    addSprig(uv, vec2(0.74, -0.52), vec2(0.48,  0.18), -0.04, 0.095, 40.0,  8.4, 0.78, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(0.92, -0.48), vec2(0.86,  0.10),  0.03, 0.098, 40.0, 10.2, 0.76, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(0.78, -0.50), vec2(0.22, -0.08), -0.06, 0.098, 38.0, 12.6, 0.80, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(0.66, -0.56), vec2(-0.04, -0.32), -0.05, 0.092, 36.0, 15.1, 0.78, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(1.04, -0.52), vec2(0.52, -0.16), -0.04, 0.102, 38.0, 17.5, 0.76, bMask, bShade, bSnow, bTwig);

    // Foreground hero sprigs catching warm fairy lights and snow dust
    addSprig(uv, vec2(0.70, -0.26), vec2(0.65,  0.26),  0.01, 0.072, 42.0, 19.2, 1.00, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(0.76, -0.34), vec2(0.36, -0.02), -0.05, 0.084, 42.0, 22.5, 0.96, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(0.96, -0.30), vec2(0.82,  0.02),  0.03, 0.086, 40.0, 25.3, 0.94, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(0.68, -0.46), vec2(0.14, -0.26), -0.05, 0.090, 40.0, 28.9, 0.95, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(0.94, -0.48), vec2(0.46, -0.28), -0.03, 0.094, 40.0, 32.4, 0.96, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(0.54, -0.56), vec2(0.02, -0.42), -0.04, 0.084, 38.0, 36.1, 0.92, bMask, bShade, bSnow, bTwig);
    addSprig(uv, vec2(0.98, -0.56), vec2(0.68, -0.34),  0.02, 0.096, 38.0, 39.7, 0.95, bMask, bShade, bSnow, bTwig);

    // ---- Draped fairy lights along curved garland arcs ----
    vec2 lights[11];
    lights[0]  = vec2(0.65,  0.16);
    lights[1]  = vec2(0.51,  0.04);
    lights[2]  = vec2(0.75,  0.02);
    lights[3]  = vec2(0.39, -0.10);
    lights[4]  = vec2(0.61, -0.12);
    lights[5]  = vec2(0.83, -0.12);
    lights[6]  = vec2(0.24, -0.24);
    lights[7]  = vec2(0.47, -0.26);
    lights[8]  = vec2(0.72, -0.25);
    lights[9]  = vec2(0.10, -0.37);
    lights[10] = vec2(0.58, -0.39);

    float needleBounce = 0.0;
    vec3 lightCore = vec3(0.0);
    vec3 lightHalo = vec3(0.0);
    for (int i = 0; i < 11; i++) {
        float dl = length(uv - lights[i]);
        float tw = 0.90 + 0.10 * sin(t * (1.2 + float(i) * 0.25) + float(i) * 2.1);
        needleBounce += exp(-dl * dl / 0.012) * tw;
        float core = exp(-dl * dl / 0.000034) * tw;
        float bloom = exp(-dl / 0.028) * 0.46 * tw + exp(-dl / 0.088) * 0.14 * tw;
        vec3 bulbCol = (i == 2 || i == 7) ? mixo(warmGold, ruby, 0.18) : warmGold;
        lightCore += mixo(bulbCol, vec3(1.0), 0.78) * core;
        lightHalo += bulbCol * bloom;
    }

    // ---- Dark night composition ----
    vec3 pineDeep = mixo(u_ga, pineMid, 0.16);
    vec3 pineRich = mixo(pineDeep, pineMid, clamp(bShade * 0.56, 0.0, 1.0));
    pineRich = mixo(pineRich, mixo(pineMid, warmGold, 0.58), clamp(needleBounce * 0.44 * bShade, 0.0, 0.72));
    pineRich = mixo(pineRich, mixo(u_gb, u_c3, 0.22) * 0.52, bTwig * 0.45);
    vec3 snowDark = mixo(mixo(u_gb, u_star, 0.62), warmGold, clamp(needleBounce * 0.38, 0.0, 0.48));
    pineRich = mixo(pineRich, snowDark, bSnow * 0.72);

    // Subtle shadowed pine canopy behind the individual foreground sprigs
    vec3 canopyCol = mixo(u_ga, pineDeep, 0.85) + warmGold * needleBounce * 0.08;
    vec3 night = mix(sky, canopyCol, underCanopy * 0.82);

    // Moonlit snowdrift under the lower-right boughs (fades into night on the left)
    float driftReach = smoothstep(-0.32, 0.35, uv.x);
    float driftLit = smoothstep(-0.52, -0.39, uv.y) * (0.60 + 0.40 * fbm3n(uv * 9.0 + 4.1));
    vec3 driftDark = mixo(mixo(u_ga, u_gb, 0.7), snowDark, (0.28 + 0.45 * driftLit + clamp(needleBounce * 0.28, 0.0, 0.35)) * driftReach);
    night = mix(night, driftDark, driftMask * smoothstep(-0.45, 0.15, uv.x));
    night = mix(night, pineRich, bMask);

    // Curved catenary garland wire draping softly across the boughs
    float wire = 0.0;
    wire = max(wire, smoothstep(0.0018, 0.0006, sdCatenary(uv, lights[1], lights[2], 0.022)));
    wire = max(wire, smoothstep(0.0018, 0.0006, sdCatenary(uv, lights[3], lights[4], 0.026)));
    wire = max(wire, smoothstep(0.0018, 0.0006, sdCatenary(uv, lights[4], lights[5], 0.024)));
    wire = max(wire, smoothstep(0.0018, 0.0006, sdCatenary(uv, lights[6], lights[7], 0.028)));
    wire = max(wire, smoothstep(0.0018, 0.0006, sdCatenary(uv, lights[7], lights[8], 0.025)));
    night = mix(night, u_ga * 0.65, wire * bMask * 0.50);

    // Deep glossy holly berry clusters
    float bBerry = 0.0;
    vec3 bHi = mixo(ruby, vec3(1.0), 0.78);
    addBerry(uv, vec2(0.58, -0.05), 0.0110, ruby, rubyDeep, bHi, night, bBerry);
    addBerry(uv, vec2(0.602, -0.062), 0.0102, ruby, rubyDeep, bHi, night, bBerry);
    addBerry(uv, vec2(0.576, -0.074), 0.0098, ruby, rubyDeep, bHi, night, bBerry);

    addBerry(uv, vec2(0.77, -0.20), 0.0115, ruby, rubyDeep, bHi, night, bBerry);
    addBerry(uv, vec2(0.794, -0.212), 0.0102, ruby, rubyDeep, bHi, night, bBerry);
    addBerry(uv, vec2(0.768, -0.224), 0.0100, ruby, rubyDeep, bHi, night, bBerry);

    addBerry(uv, vec2(0.33, -0.22), 0.0112, ruby, rubyDeep, bHi, night, bBerry);
    addBerry(uv, vec2(0.354, -0.232), 0.0100, ruby, rubyDeep, bHi, night, bBerry);
    addBerry(uv, vec2(0.328, -0.244), 0.0098, ruby, rubyDeep, bHi, night, bBerry);

    addBerry(uv, vec2(0.54, -0.34), 0.0118, ruby, rubyDeep, bHi, night, bBerry);
    addBerry(uv, vec2(0.565, -0.352), 0.0104, ruby, rubyDeep, bHi, night, bBerry);
    addBerry(uv, vec2(0.538, -0.364), 0.0100, ruby, rubyDeep, bHi, night, bBerry);

    // Blown-glass ornaments with brushed gold crowns
    vec3 emitAcc = lightHalo * 0.48 + lightCore * 0.30;
    addBaubleOrnament(uv, vec2(0.57,  0.085), 0.027, 0.0, ruby, rubyDeep, warmGold, warmGold, night, emitAcc);
    addBaubleOrnament(uv, vec2(0.78, -0.065), 0.024, 0.0, warmGold, goldDeep, warmGold, warmGold, night, emitAcc);
    addBaubleOrnament(uv, vec2(0.36, -0.155), 0.025, 0.0, ruby, rubyDeep, warmGold, warmGold, night, emitAcc);

    night += lightCore * 0.88 + lightHalo * 0.45;

    // Gentle multi-depth snowfall across the winter sky
    float snowFar = snowField(uv, 17.0, 0.14, 0.032, 0.022, vec2(0.02 * t, 0.05 * t));
    float snowMid = snowField(uv, 9.0, 0.10, 0.028, 0.013, vec2(-0.015 * t + 3.1, 0.08 * t + 1.7));
    float snowNear = snowField(uv, 4.4, 0.06, 0.030, 0.024, vec2(0.03 * t + 7.4, 0.12 * t + 5.2));
    float snowAmt = clamp(snowFar * 0.28 + snowMid * 0.44 + snowNear * 0.28, 0.0, 0.85);
    night = mix(night, mixo(u_star, vec3(1.0), 0.48), snowAmt * 0.56);

    nightN = grey(night, u_desat * 0.30) * u_gain;
    emitN = min(emitAcc, warmGold * 0.90 + 0.05);

    // ---- Light cut: frosted botanical winter illustration on warm parchment ----
    dawnN = vec3(0.0);
    if (wantDawn) {
        vec3 paper = dawnBase;
        float sunWash = gauss(length(uv - vec2(-0.35, 0.26)) / 0.95);
        paper = mixo(paper, mixo(u_c3, vec3(1.0), 0.78), sunWash * 0.22);
        // Subtle sunlit bokeh warmth tucked behind the pine boughs
        paper = mixo(paper, mixo(u_c3, vec3(1.0), 0.65), bushHalo * 0.14);

        vec3 driftLight = mixo(dawnBase, vec3(1.0), 0.72);
        paper = mix(paper, driftLight, driftMask * 0.78);

        // Soft spruce under-canopy shadow on paper
        vec3 canopyLight = mixo(u_c2, vec3(0.06, 0.14, 0.10), 0.48);
        paper = mix(paper, canopyLight, underCanopy * 0.72);

        vec3 pineDarkInk = mixo(u_c2, vec3(0.07, 0.15, 0.10), 0.36);
        vec3 pineLightInk = mixo(u_c2, u_c3, 0.18);
        vec3 pineDawn = mixo(pineDarkInk, pineLightInk, clamp(bShade * 0.86, 0.0, 1.0));
        pineDawn = mixo(pineDawn, vec3(0.42, 0.30, 0.20), bTwig * 0.45);
        pineDawn = mixo(pineDawn, mixo(dawnBase, vec3(1.0), 0.86), bSnow * 0.90);
        paper = mix(paper, pineDawn, bMask);

        float dBerry = 0.0;
        vec3 rubyL = mixo(u_c1, vec3(0.72, 0.08, 0.14), 0.35);
        vec3 rubyLDeep = mixo(rubyL, vec3(0.18, 0.02, 0.04), 0.55);
        vec3 dHi = mixo(rubyL, vec3(1.0), 0.80);
        addBerry(uv, vec2(0.58, -0.05), 0.0110, rubyL, rubyLDeep, dHi, paper, dBerry);
        addBerry(uv, vec2(0.602, -0.062), 0.0102, rubyL, rubyLDeep, dHi, paper, dBerry);
        addBerry(uv, vec2(0.576, -0.074), 0.0098, rubyL, rubyLDeep, dHi, paper, dBerry);

        addBerry(uv, vec2(0.77, -0.20), 0.0115, rubyL, rubyLDeep, dHi, paper, dBerry);
        addBerry(uv, vec2(0.794, -0.212), 0.0102, rubyL, rubyLDeep, dHi, paper, dBerry);
        addBerry(uv, vec2(0.768, -0.224), 0.0100, rubyL, rubyLDeep, dHi, paper, dBerry);

        addBerry(uv, vec2(0.33, -0.22), 0.0112, rubyL, rubyLDeep, dHi, paper, dBerry);
        addBerry(uv, vec2(0.354, -0.232), 0.0100, rubyL, rubyLDeep, dHi, paper, dBerry);
        addBerry(uv, vec2(0.328, -0.244), 0.0098, rubyL, rubyLDeep, dHi, paper, dBerry);

        addBerry(uv, vec2(0.54, -0.34), 0.0118, rubyL, rubyLDeep, dHi, paper, dBerry);
        addBerry(uv, vec2(0.565, -0.352), 0.0104, rubyL, rubyLDeep, dHi, paper, dBerry);
        addBerry(uv, vec2(0.538, -0.364), 0.0100, rubyL, rubyLDeep, dHi, paper, dBerry);

        vec3 dummyEmit = vec3(0.0);
        vec3 goldL = mixo(u_c3, vec3(0.92, 0.72, 0.28), 0.35);
        vec3 goldLDeep = mixo(goldL, vec3(0.38, 0.24, 0.04), 0.55);
        addBaubleOrnament(uv, vec2(0.57,  0.085), 0.027, 1.0, rubyL, rubyLDeep, goldL, mixo(goldL, vec3(1.0), 0.45), paper, dummyEmit);
        addBaubleOrnament(uv, vec2(0.78, -0.065), 0.024, 1.0, goldL, goldLDeep, goldL, mixo(goldL, vec3(1.0), 0.45), paper, dummyEmit);
        addBaubleOrnament(uv, vec2(0.36, -0.155), 0.025, 1.0, rubyL, rubyLDeep, goldL, mixo(goldL, vec3(1.0), 0.45), paper, dummyEmit);

        vec3 goldGlint = mixo(goldL, vec3(1.0), 0.58);
        paper = mix(paper, goldGlint, clamp(length(lightCore) * 0.70 + length(lightHalo) * 0.20, 0.0, 0.72));
        paper = mix(paper, vec3(1.0), snowAmt * 0.80);
        dawnN = paper;
    }
}
