// holiday/bough.glsl -- Bough (u_look 0): lush layered evergreen spruce boughs
// framing the right and lower-right with branched lateral sprays, gravity-hung
// blown-glass ornaments physically hooked onto overhanging branches, backlit
// and draped warm fairy lights, botanical holly accents, and gentle snowfall.
// The light cut renders frosted Nordic spruce and jewel ornaments over warm
// winter parchment.

// Natural conifer bough spine: arches gently under gravity with a slight
// upward spruce tip curl. Shared by foliage and ornament hooks so every wire
// attaches directly onto an overhanging branch stem.
vec2 boughPt(vec2 root, vec2 tip, float bend, float curl, float u) {
    vec2 axis = tip - root;
    float L = length(axis);
    vec2 dir = axis / max(L, 1e-5);
    vec2 perp = vec2(-dir.y, dir.x);
    float arch = bend * u * (1.0 - 0.55 * u) + curl * u * u * u;
    return root + axis * u + perp * arch;
}

// One curved evergreen spruce shoot with naturally splayed, slightly varied
// forward-swept needles, deep inner stem AO, peeking cinnamon bark, and
// upper-crest hoarfrost/snow.
// Returns vec4(alpha, needleLight, snowCap, barkMask).
vec4 coniferShoot(vec2 p, vec2 root, vec2 tip, float bend, float curl,
                  float halfW, float density, float seed) {
    vec2 axis = tip - root;
    float L = length(axis);
    vec2 dir = axis / max(L, 1e-5);
    vec2 perp = vec2(-dir.y, dir.x);
    vec2 d = p - root;
    float x = dot(d, dir);
    float u = x / max(L, 1e-5);
    if (u < -0.06 || u > 1.14) return vec4(0.0);

    float arch = bend * u * (1.0 - 0.55 * u) + curl * u * u * u;
    float v = dot(d, perp) - arch;
    float av = abs(v);
    if (av > halfW * 1.60) return vec4(0.0);

    // Organic seasonal-flush width variation so shoots feel lush, not ruler-straight
    float whorl = 0.86 + 0.18 * sin(u * 15.0 + seed * 2.1) + 0.07 * sin(u * 29.0 + seed * 4.3);
    float env = smoothstep(-0.04, 0.14, u) * smoothstep(1.08, 0.05, u);
    float localW = halfW * (0.22 + 0.86 * pow(max(env, 0.0), 0.55)) * whorl;

    // Woody inner stem (mostly veiled by dense 3D bottlebrush needles)
    float twigW = 0.0038 * mix(1.30, 0.26, clamp(u, 0.0, 1.0));
    float twig = smoothstep(twigW + 0.0016, twigW * 0.24, av)
               * smoothstep(-0.02, 0.05, u) * smoothstep(0.94, 0.76, u);

    // Textured inner needle bed along the stem (breaks any flat stripe down center)
    float coreW = localW * 0.34;
    float coreN = vnoise(vec2(u * 26.0 + seed, v * 64.0));
    float core = smoothstep(coreW * (0.76 + 0.52 * coreN), coreW * 0.12, av)
               * smoothstep(-0.01, 0.09, u) * smoothstep(1.01, 0.84, u);

    float sideSign = v >= 0.0 ? 1.0 : -1.0;
    float rn = av / max(localW, 1e-4);
    float curve = av * (0.92 + 0.42 * rn);
    // Low-frequency organic splay variation so needles don't read like uniform comb teeth
    float splayN = (vnoise(vec2(u * 9.5 + seed * 1.3, sideSign * 3.1 + seed)) - 0.5) * 0.26;
    float jitter = (vnoise(vec2(u * 17.0 + seed, sideSign * 6.3 + seed)) - 0.5) * 0.72;

    // Four staggered needle strata (outer sweeping, mid angled, fine upright, inner tuft)
    float kA = density * (1.20 + splayN) / max(L, 0.05);
    float cA = u * density - curve * kA + jitter;
    float idA = floor(cA);
    float hA = hash(vec2(idA, seed + sideSign * 7.1));
    float lenA = localW * (0.62 + 0.56 * hA);
    float nA = smoothstep(0.35, 0.06, abs(fract(cA) - 0.5))
             * smoothstep(lenA + 0.0030, lenA * 0.38, av)
             * smoothstep(-0.01, 0.07, u) * smoothstep(1.06, 0.90, u);

    float kB = density * (0.86 - splayN * 0.7) / max(L, 0.05);
    float cB = u * (density * 0.85) - curve * kB + 0.43 - jitter * 0.62;
    float idB = floor(cB);
    float hB = hash(vec2(idB + 23.0, seed * 1.7 - sideSign * 5.3));
    float lenB = localW * (0.54 + 0.56 * hB);
    float nB = smoothstep(0.38, 0.07, abs(fract(cB) - 0.5))
             * smoothstep(lenB + 0.0030, lenB * 0.32, av)
             * smoothstep(0.0, 0.09, u) * smoothstep(1.05, 0.86, u);

    float kC = density * (1.58 + splayN * 0.5) / max(L, 0.05);
    float cC = u * (density * 1.28) - av * kC + 0.19 + jitter * 0.48;
    float idC = floor(cC);
    float hC = hash(vec2(idC + 51.0, seed * 2.3 + sideSign * 2.9));
    float lenC = localW * (0.36 + 0.38 * hC);
    float nC = smoothstep(0.32, 0.05, abs(fract(cC) - 0.5))
             * smoothstep(lenC + 0.0024, lenC * 0.30, av)
             * smoothstep(0.01, 0.12, u) * smoothstep(1.03, 0.88, u);

    // Radiating needle rosette at the shoot tip (smooth center fill avoids any tip pinch)
    vec2 td = vec2(u - 0.96, v / max(L, 0.05));
    float tr = length(td);
    float tang = atan(td.y, td.x);
    float tipR = localW / max(L, 0.05) * 1.32;
    float tuftRays = smoothstep(0.42, 0.08, abs(fract(tang * 5.8 + seed) - 0.5));
    float tuft = mix(0.85, tuftRays, smoothstep(0.004, 0.020, tr))
               * smoothstep(tipR, 0.004, tr)
               * smoothstep(1.36, 0.10, abs(tang));

    float needles = clamp(max(max(nA, nB * 0.92), max(nC * 0.86, tuft * 0.90)), 0.0, 1.0);
    float alpha = clamp(max(max(needles, core * 0.84), twig), 0.0, 1.0);

    // 3D cylindrical shoot shading: deep crotch AO, per-needle glossy variation,
    // and upward-facing skylight & frost catch.
    float sideUp = dot(perp * sideSign, vec2(0.0, 1.0));
    float stemAO = smoothstep(0.04, 0.64, rn);
    float needleVar = 0.55 * hA + 0.30 * hB + 0.15 * hC;
    float tipLit = clamp(0.12 + 0.50 * stemAO + 0.24 * needleVar + 0.16 * smoothstep(-0.35, 0.65, sideUp), 0.0, 1.0);

    float snN = fbm3n(p * 19.0 + vec2(seed * 3.1, seed * 1.7));
    float snow = alpha * smoothstep(0.04, 0.62, sideUp)
               * smoothstep(0.16, 0.78, rn)
               * smoothstep(0.38, 0.72, snN);

    float bark = twig * (1.0 - max(nC, needles * 0.80));
    return vec4(alpha, tipLit, snow, bark);
}

void addShoot(vec2 p, vec2 root, vec2 tip, float bend, float curl,
              float halfW, float density, float seed, float depthTint,
              inout float mask, inout float shade, inout float snow, inout float bark) {
    vec4 s = coniferShoot(p, root, tip, bend, curl, halfW, density, seed);
    if (s.x <= 0.001) return;
    float a = s.x;
    mask = clamp(mask + a * (1.0 - mask), 0.0, 1.0);
    shade = mix(shade, mix(0.14, 0.98, s.y) * depthTint, a);
    snow = mix(snow, s.z, a);
    bark = mix(bark, s.w, a);
}

// Soft cast shadow from a foreground branch onto deeper foliage behind it.
float shootShadow(vec2 p, vec2 root, vec2 tip, float bend, float curl, float halfW) {
    vec2 sp = p - vec2(0.008, -0.012);
    vec2 axis = tip - root;
    float L = length(axis);
    vec2 dir = axis / max(L, 1e-5);
    vec2 perp = vec2(-dir.y, dir.x);
    vec2 d = sp - root;
    float u = dot(d, dir) / max(L, 1e-5);
    if (u < -0.05 || u > 1.10) return 0.0;
    float arch = bend * u * (1.0 - 0.55 * u) + curl * u * u * u;
    float av = abs(dot(d, perp) - arch);
    float env = smoothstep(-0.04, 0.14, u) * smoothstep(1.06, 0.06, u);
    float localW = halfW * (0.25 + 0.85 * pow(max(env, 0.0), 0.6));
    return smoothstep(localW * 1.15, localW * 0.15, av) * smoothstep(-0.02, 0.10, u) * smoothstep(1.04, 0.82, u);
}

// Draped catenary fairy-light wire sagging naturally between two bulbs.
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

// Waxy scalloped dark holly leaf tucked deep at branch forks.
void addHollyLeaf(vec2 p, vec2 base, float angle, float len, float lightMode,
                  vec3 leafDark, vec3 leafLit, inout vec3 col) {
    vec2 q = rot2(-angle) * (p - base);
    float u = q.x / max(len, 1e-4);
    if (u < -0.08 || u > 1.15 || abs(q.y) > len * 0.58) return;
    // Soft cast shadow under the leaf
    vec2 qs = rot2(-angle) * (p - (base + vec2(0.003, -0.004)));
    float us = qs.x / max(len, 1e-4);
    float ws = len * 0.34 * sin(clamp(us, 0.0, 1.0) * 3.14159);
    float lsh = smoothstep(ws + 0.004, ws * 0.3, abs(qs.y)) * smoothstep(0.0, 0.12, us) * smoothstep(1.05, 0.88, us);
    col *= 1.0 - (lightMode > 0.5 ? 0.22 : 0.36) * lsh;

    float baseW = len * 0.34 * sin(clamp(u, 0.0, 1.0) * 3.14159);
    float scallop = 1.0 - 0.26 * pow(abs(sin(u * 3.14159 * 3.0)), 0.7);
    float w = baseW * scallop;
    float m = smoothstep(w + 0.0016, w - 0.0011, abs(q.y))
            * smoothstep(-0.02, 0.06, u) * smoothstep(1.03, 0.94, u);
    if (m <= 0.001) return;
    float midrib = gauss(q.y / max(len * 0.028, 1e-4)) * smoothstep(0.95, 0.10, u);
    float sideShade = smoothstep(-w, w, q.y) * 0.38 + 0.28 * smoothstep(0.0, 0.85, u);
    vec3 lc = mixo(leafDark, leafLit, clamp(sideShade + midrib * 0.24, 0.0, 1.0));
    // Waxy cuticle sheen on upper half
    lc += vec3(0.09, 0.12, 0.09) * pow(max(sideShade, 0.0), 3.2) * (lightMode > 0.5 ? 0.55 : 1.0);
    col = mix(col, lc, m);
}

// Glossy deep ruby holly berry with contact shadow and crisp dual specular.
void addBerry(vec2 p, vec2 c, float rad, vec3 berryCol, vec3 deepCol, vec3 hiCol,
              vec3 warmGlow, inout vec3 col) {
    vec2 d = p - c;
    float dist = length(d);
    if (dist > rad * 2.4) return;
    float sh = smoothstep(rad * 1.90, rad * 0.62, length(d - vec2(0.0022, -0.0030)));
    col *= 1.0 - 0.48 * sh * (1.0 - smoothstep(rad, rad * 0.84, dist));
    float m = smoothstep(rad + 0.0013, rad - 0.0008, dist);
    if (m <= 0.001) return;
    vec2 n2 = d / max(rad, 1e-5);
    float nz = sqrt(max(1.0 - dot(n2, n2), 0.0));
    vec3 n = vec3(n2, nz);
    vec3 L = normalize(vec3(-0.38, 0.58, 0.72));
    vec3 H = normalize(L + vec3(0.0, 0.0, 1.0));
    float diff = max(dot(n, L), 0.0);
    float spec = pow(max(dot(n, H), 0.0), 76.0);
    float warmBounce = smoothstep(0.25, -0.75, n2.y) * 0.18;
    float rim = pow(1.0 - nz, 3.0) * 0.24;
    vec3 b = mixo(deepCol, berryCol, 0.16 + 0.84 * diff)
           + warmGlow * warmBounce
           + hiCol * (spec * 1.08 + rim);
    col = mix(col, clamp(b, 0.0, 1.0), m);
}

// Blown-glass holiday bauble physically suspended from `hookPt` on an
// overhanging spruce branch with realistic short hook drop and slight sway.
// `style`: 0 = glossy jewel w/ delicate gold filigree band, 1 = fluted
// brushed-metallic melon-ribbed, 2 = glossy jewel w/ delicate starburst glint.
void addBaubleOrnament(vec2 p, vec2 hookPt, float dropLen, float rad, float sway,
                       float style, float lightMode, float depthDim,
                       vec3 glassCol, vec3 deepGlass, vec3 goldCol, vec3 warmGlow,
                       inout vec3 col, inout vec3 emitAcc) {
    // Rotate locally around hookPt by slight natural sway so ornament hangs naturally
    vec2 lp = rot2(-sway) * (p - hookPt);
    vec2 centerLocal = vec2(0.0, -dropLen);

    if (abs(lp.x) > rad * 2.3 || lp.y > 0.016 || lp.y < -dropLen - rad * 2.0) {
        return;
    }

    // ---- Short brass/gold wire shepherd's hook anchored onto the branch at (0,0) ----
    vec2 eyePos = centerLocal + vec2(0.0, rad * 1.15);
    float tt;
    float wd = sdSeg(lp, eyePos + vec2(0.0, rad * 0.09), vec2(0.0, 0.0), tt);
    float wire = smoothstep(0.0014, 0.0004, wd);
    // Tiny wire loop hooking around the branch stem
    vec2 hk = lp - vec2(0.0020, 0.0014);
    float hkAng = atan(hk.y, hk.x);
    float hookLoop = smoothstep(0.0014, 0.0004, abs(length(hk) - 0.0036))
                   * smoothstep(-1.4, -0.4, hkAng);
    vec3 wireCol = mixo(goldCol * 0.52, mixo(goldCol, vec3(1.0), 0.42), 0.55) * depthDim;
    col = mix(col, wireCol, clamp(max(wire * 0.80, hookLoop * 0.88), 0.0, 1.0));

    // Gold eyelet ring atop the crown cap
    vec2 lr = lp - eyePos;
    float hring = smoothstep(0.0013, 0.0004, abs(length(lr) - rad * 0.11));
    col = mix(col, mixo(goldCol, vec3(1.0), 0.38) * depthDim, hring * 0.90);

    vec2 d = lp - centerLocal;
    float dist = length(d);

    // Directional drop shadow + ambient contact darkening on foliage behind bauble
    float shDist = length(d - vec2(0.0065, -0.0085));
    float dropSh = smoothstep(rad * 1.62, rad * 0.58, shDist);
    float shStrength = lightMode > 0.5 ? 0.36 : 0.60;
    col *= 1.0 - shStrength * dropSh * smoothstep(rad * 0.80, rad * 1.18, dist);

    // Sculpted fluted brushed-gold crown cap seating onto the glass neck
    vec2 capD = lp - (centerLocal + vec2(0.0, rad * 0.96));
    float capW = rad * mix(0.24, 0.18, smoothstep(-rad * 0.11, rad * 0.12, capD.y));
    float capX = abs(capD.x) - capW;
    float capY = abs(capD.y) - rad * 0.12;
    float capDist = length(max(vec2(capX, capY), 0.0)) + min(max(capX, capY), 0.0);
    float capMask = smoothstep(0.0012, -0.0007, capDist);
    if (capMask > 0.001) {
        float nx = capD.x / max(capW, 1e-4);
        float flutes = 0.5 + 0.5 * cos(nx * 14.0);
        float cyl = 0.44 + 0.56 * cos(nx * 1.75 - 0.55);
        float collarDark = smoothstep(-rad * 0.04, -rad * 0.12, capD.y);
        vec3 capDark = mixo(goldCol * 0.36, vec3(0.12, 0.08, 0.02), 0.45);
        vec3 capHi = mixo(goldCol, vec3(1.0), 0.66);
        vec3 capCol = mixo(capDark, capHi, clamp(cyl * 0.72 + flutes * 0.28, 0.0, 1.0));
        capCol *= (1.0 - 0.28 * collarDark) * depthDim;
        col = mix(col, capCol, capMask);
    }

    // ---- Spherical blown-glass body ----
    float sphere = smoothstep(rad + 0.0013, rad - 0.0008, dist);
    if (sphere <= 0.001) return;

    vec2 n2 = d / max(rad, 1e-5);
    float nz = sqrt(max(1.0 - dot(n2, n2), 0.0));
    vec3 n = vec3(n2, nz);

    float ribShade = 0.0;
    if (style > 0.5 && style < 1.5) {
        float phi = atan(n.x, n.z);
        float rib = cos(phi * 14.0);
        float ribMask = smoothstep(0.92, 0.34, abs(n.y));
        n = normalize(n + vec3(sin(phi * 14.0) * 0.15 * ribMask, 0.0, 0.0));
        ribShade = rib * 0.11 * ribMask;
    }

    vec3 Lkey = normalize(vec3(-0.42, 0.56, 0.71));
    vec3 Lwarm = normalize(vec3(0.56, -0.36, 0.74));
    vec3 Hkey = normalize(Lkey + vec3(0.0, 0.0, 1.0));
    vec3 Hwarm = normalize(Lwarm + vec3(0.0, 0.0, 1.0));

    float ndl = max(dot(n, Lkey), 0.0);
    float ndw = max(dot(n, Lwarm), 0.0);
    float fres = pow(1.0 - nz, 3.0);
    float specSharp = pow(max(dot(n, Hkey), 0.0), style > 0.5 && style < 1.5 ? 44.0 : 104.0);
    float specBroad = pow(max(dot(n, Hkey), 0.0), 14.0);
    float warmSpec = pow(max(dot(n, Hwarm), 0.0), 32.0);

    // Curved upper-left window/sky highlight + subtle room/tree bokeh glints in glass
    vec2 winP = (n2 - vec2(-0.34, 0.36)) * vec2(1.45, 1.02);
    float winRef = gauss(length(winP) / 0.20) * (style > 0.5 && style < 1.5 ? 0.22 : 0.42);
    float reflA = gauss(length(n2 - vec2(0.38, -0.22)) / 0.072) * 0.58;
    float reflB = gauss(length(n2 - vec2(-0.20, -0.44)) / 0.052) * 0.38;
    float reflC = gauss(length(n2 - vec2(0.24, 0.26)) / 0.048) * 0.30;

    // Deep dark-pine environment reflection band along curved lower-right rim
    float envDark = smoothstep(-0.18, 0.65, n2.x * 0.62 - n2.y * 0.78) * (1.0 - fres * 0.52);
    float topCapAO = smoothstep(0.66, 0.96, n2.y) * smoothstep(0.42, 0.0, abs(n2.x));

    vec3 body = mixo(deepGlass, glassCol, clamp(0.15 + 0.82 * pow(ndl, 0.84) + ribShade, 0.0, 1.0));
    body = mixo(body, deepGlass * 0.56, envDark * 0.48);
    body *= 1.0 - 0.40 * topCapAO;

    if (style < 0.5) {
        float eq = n2.y + 0.06 * sin(n2.x * 3.14159);
        float fineA = gauss((abs(eq) - 0.095) / 0.013);
        float fineB = gauss(eq / 0.024) * (0.42 + 0.58 * smoothstep(0.15, 0.85, cos(n2.x * 26.0)));
        float filigree = clamp(fineA * 0.68 + fineB * 0.58, 0.0, 1.0) * smoothstep(0.95, 0.62, abs(n2.x));
        vec3 filCol = mixo(goldCol * 0.70, mixo(goldCol, vec3(1.0), 0.52), 0.35 + 0.65 * ndl);
        body = mixo(body, filCol, filigree * 0.80);
    }
    if (style > 1.5) {
        vec2 sd = n2 - vec2(-0.08, -0.04);
        float sr = length(sd);
        float sa = atan(sd.y, sd.x);
        float rays = pow(abs(cos(sa * 4.0)), 14.0) * gauss(sr / 0.24)
                   + pow(abs(cos(sa * 4.0 + 0.3927)), 18.0) * gauss(sr / 0.14) * 0.7;
        float dotC = gauss(sr / 0.038);
        vec3 starCol = mixo(goldCol, vec3(1.0), 0.65);
        body = mixo(body, starCol, clamp((rays * 0.52 + dotC * 0.68) * (0.45 + 0.55 * ndl), 0.0, 0.78));
    }

    body += warmGlow * (ndw * 0.18 + warmSpec * 0.36 + (reflA + reflB + reflC) * (lightMode > 0.5 ? 0.28 : 0.65));
    vec3 specCol = mixo(warmGlow, vec3(1.0), lightMode > 0.5 ? 0.74 : 0.60);
    body += specCol * (specSharp * 1.15 + specBroad * 0.16 + winRef);
    body += mixo(glassCol, warmGlow, 0.45) * fres * (lightMode > 0.5 ? 0.20 : 0.46);
    body *= depthDim;

    col = mix(col, clamp(body, 0.0, 1.0), sphere);
    emitAcc += (mixo(glassCol, warmGlow, 0.65) * (specSharp * 0.24 + (reflA + reflB) * 0.15 + fres * 0.08)) * sphere * depthDim;
}

vec3 shadePineDark(vec3 pineDeep, vec3 pineMid, vec3 warmGold, vec3 barkCol, vec3 snowDark,
                   vec3 ornBounce, float shade, float snow, float bark, float bounce, float layerDim) {
    // Rich blue-spruce shadow -> lush emerald pine midtone -> warm golden light bounce
    vec3 c = mixo(pineDeep, pineMid, clamp(shade * 0.64, 0.0, 1.0)) * layerDim;
    c = mixo(c, mixo(pineMid, warmGold, 0.58), clamp(bounce * 0.46 * (0.28 + 0.72 * shade), 0.0, 0.74));
    c += ornBounce * (0.25 + 0.75 * shade) * layerDim;
    c = mixo(c, barkCol * layerDim, bark * 0.52);
    c = mixo(c, snowDark * (0.76 + 0.24 * layerDim), snow * 0.72);
    return c;
}

vec3 shadePineLight(vec3 pineDarkInk, vec3 pineLightInk, vec3 warmGold, vec3 snowLight,
                    vec3 ornBounce, float shade, float snow, float bark, float bounce, float layerDim) {
    vec3 c = mixo(pineDarkInk, pineLightInk, clamp(shade * 0.84 * layerDim, 0.0, 1.0));
    c = mixo(c, mixo(pineLightInk, warmGold, 0.44), clamp(bounce * 0.20 * shade, 0.0, 0.30));
    c += ornBounce * 0.45 * shade;
    c = mixo(c, vec3(0.38, 0.25, 0.16), bark * 0.48);
    c = mixo(c, snowLight, snow * 0.88);
    return c;
}

void bough(vec2 uv, out vec3 nightN, out vec3 dawnN, out vec3 emitN) {
    float t = u_time * u_live;
    vec3 warmGold = mixo(u_c3, vec3(1.0, 0.84, 0.44), 0.38);
    vec3 pineMid = u_c2;
    vec3 ruby = mixo(u_c1, vec3(0.76, 0.08, 0.15), 0.48);
    vec3 rubyDeep = mixo(ruby, vec3(0.13, 0.015, 0.03), 0.72);
    vec3 goldChampagne = mixo(warmGold, vec3(0.95, 0.80, 0.46), 0.45);
    vec3 goldDeep = mixo(goldChampagne, vec3(0.28, 0.16, 0.03), 0.66);

    // ---- Midnight winter sky + crisp stars + distant warm tree-light bokeh ----
    vec3 sky = holidayNightBase(uv);
    float stars = holidayStars(0.0);
    sky += u_star * stars * 0.48 * u_stars * smoothstep(-0.34, 0.24, uv.y);

    float bokehZone = smoothstep(0.30, -0.34, uv.y) * smoothstep(-0.70, 0.48, uv.x);
    vec3 bgBokeh = bokehField(uv, 3.0, 0.36, 0.14, 0.28, 0.068, 0.18, vec2(1.9, -0.6),
                              warmGold, ruby, pineMid, 0.64, 0.24);
    sky += bgBokeh * 0.20 * bokehZone;
    float treeAura = gauss(length((uv - vec2(0.58, -0.22)) * vec2(0.78, 0.98)) / 0.56);
    sky += mixo(pineMid * 0.62, warmGold, 0.48) * treeAura * 0.19;

    // Gentle snowbank tucked beneath the lower-right boughs
    float driftH = -0.488 + 0.065 * smoothstep(-0.24, 0.56, uv.x)
                 + 0.013 * sin(uv.x * 4.2 - 0.4) + 0.006 * fbm3n(uv * 6.0 + 1.9);
    float driftMask = smoothstep(driftH + 0.008, driftH - 0.005, uv.y);

    // =========================================================================
    // BRANCHED CONICAL EVERGREEN BOUGH ARCHITECTURE (3 composited depth tiers)
    // Stays gracefully below the top-right Quick Settings card while fanning
    // naturally with angled forked lateral sprays (not parallel spikes).
    // =========================================================================

    // Primary overhanging boughs that carry gravity-hung ornaments
    // Tier 1 (upper-mid, cleanly beneath Quick Settings)
    vec2 t1Root  = vec2(1.00,  0.14); vec2 t1Tip  = vec2(0.28,  0.09); float t1Bend  = 0.038; float t1Curl  = -0.015;
    vec2 t1ORoot = vec2(0.98,  0.06); vec2 t1OTip = vec2(0.56,  0.01); float t1OBend = 0.026; float t1OCurl = -0.010;
    // Tier 2 (mid hero sweeping bough)
    vec2 t2Root  = vec2(1.02, -0.08); vec2 t2Tip  = vec2(0.05, -0.14); float t2Bend  = 0.044; float t2Curl  = -0.018;
    vec2 t2LRoot = vec2(0.96, -0.17); vec2 t2LTip = vec2(0.46, -0.21); float t2LBend = 0.026; float t2LCurl = -0.010;
    // Tier 3 (low reaching & grounding boughs)
    vec2 t3URoot = vec2(0.48, -0.29); vec2 t3UTip = vec2(-0.06,-0.32); float t3UBend = 0.024; float t3UCurl = -0.010;
    vec2 t3MRoot = vec2(0.92, -0.33); vec2 t3MTip = vec2(0.30, -0.37); float t3MBend = 0.026; float t3MCurl = -0.010;
    vec2 t3Root  = vec2(1.00, -0.40); vec2 t3Tip  = vec2(-0.16,-0.44); float t3Bend  = 0.032; float t3Curl  = -0.014;

    // Exact branch attachment points on overhanging boughs (short realistic hook drop!)
    vec2 hookHeroRuby = boughPt(t1Root,  t1Tip,  t1Bend,  t1Curl,  0.60); // (~0.568,  0.117)
    vec2 hookDeepGold = boughPt(t1ORoot, t1OTip, t1OBend, t1OCurl, 0.62); // (~0.719,  0.035)
    vec2 hookHeroGold = boughPt(t2Root,  t2Tip,  t2Bend,  t2Curl,  0.72); // (~0.314, -0.117)
    vec2 hookDeepRuby = boughPt(t2LRoot, t2LTip, t2LBend, t2LCurl, 0.66); // (~0.630, -0.193)
    vec2 hookLowRuby  = boughPt(t3URoot, t3UTip, t3UBend, t3UCurl, 0.72); // (~0.091, -0.305)
    vec2 hookDeepLow  = boughPt(t3MRoot, t3MTip, t3MBend, t3MCurl, 0.68); // (~0.498, -0.354)

    // Subtle colored bounce light radiated onto surrounding pine needles near each bauble
    vec2 cHeroRuby = hookHeroRuby - vec2(0.0, 0.060);
    vec2 cHeroGold = hookHeroGold - vec2(0.0, 0.056);
    vec2 cDeepRuby = hookDeepRuby - vec2(0.0, 0.050);
    vec3 ornBounce = ruby * (exp(-dot(uv - cHeroRuby, uv - cHeroRuby) / 0.0045) * 0.22
                           + exp(-dot(uv - cDeepRuby, uv - cDeepRuby) / 0.0035) * 0.16)
                   + warmGold * exp(-dot(uv - cHeroGold, uv - cHeroGold) / 0.0042) * 0.20;

    // ---- LAYER 0: Deep shadowed interior spruce sprays (fills tree body organically) ----
    // Kept tight to the deep interior right edge so light mode never shows a blurry fog stain
    vec2 bc = (uv - vec2(0.84, -0.26)) * vec2(1.10, 1.15);
    float underCanopy = smoothstep(0.40 + fbm3n(uv * 10.0 + 3.4) * 0.07, 0.10, length(bc))
                      * smoothstep(0.20, -0.14, uv.y);

    float l0M = 0.0, l0S = 0.0, l0Sn = 0.0, l0B = 0.0;
    addShoot(uv, vec2(1.02,  0.20), vec2(0.46,  0.19),  0.030, -0.010, 0.066, 38.0,  1.4, 0.60, l0M, l0S, l0Sn, l0B);
    addShoot(uv, vec2(0.84,  0.12), vec2(0.38,  0.21), -0.022,  0.008, 0.056, 36.0,  2.8, 0.58, l0M, l0S, l0Sn, l0B);
    addShoot(uv, vec2(1.04,  0.03), vec2(0.24,  0.00),  0.040, -0.014, 0.074, 36.0,  4.1, 0.56, l0M, l0S, l0Sn, l0B);
    addShoot(uv, vec2(0.76, -0.02), vec2(0.32,  0.06), -0.020,  0.010, 0.058, 36.0,  5.6, 0.55, l0M, l0S, l0Sn, l0B);
    addShoot(uv, vec2(1.02, -0.14), vec2(0.16, -0.24),  0.038, -0.014, 0.076, 34.0,  7.2, 0.54, l0M, l0S, l0Sn, l0B);
    addShoot(uv, vec2(0.82, -0.18), vec2(0.36, -0.04), -0.024,  0.010, 0.064, 34.0,  8.9, 0.54, l0M, l0S, l0Sn, l0B);
    addShoot(uv, vec2(0.96, -0.28), vec2(0.12, -0.34),  0.034, -0.012, 0.076, 34.0, 10.4, 0.56, l0M, l0S, l0Sn, l0B);
    addShoot(uv, vec2(0.94, -0.44), vec2(-0.02,-0.48),  0.030, -0.010, 0.078, 34.0, 12.1, 0.56, l0M, l0S, l0Sn, l0B);
    addShoot(uv, vec2(0.74, -0.42), vec2(0.32, -0.24), -0.020,  0.010, 0.066, 34.0, 13.5, 0.54, l0M, l0S, l0Sn, l0B);

    // ---- LAYER 1: Main sweeping boughs + angled forked sprays (breaks parallelism) ----
    float l1M = 0.0, l1S = 0.0, l1Sn = 0.0, l1B = 0.0;
    // Tier 1 compound bough + upward/downward lateral forks
    addShoot(uv, t1Root,  t1Tip,  t1Bend,  t1Curl,  0.058, 46.0, 15.2, 0.92, l1M, l1S, l1Sn, l1B);
    addShoot(uv, vec2(0.76,  0.13), vec2(0.46,  0.22), -0.018,  0.008, 0.046, 44.0, 17.5, 0.88, l1M, l1S, l1Sn, l1B);
    addShoot(uv, vec2(0.56,  0.12), vec2(0.34,  0.17), -0.014,  0.006, 0.040, 44.0, 19.1, 0.86, l1M, l1S, l1Sn, l1B);
    addShoot(uv, vec2(0.92,  0.10), vec2(0.66,  0.21), -0.016,  0.008, 0.046, 44.0, 19.9, 0.84, l1M, l1S, l1Sn, l1B);
    addShoot(uv, t1ORoot, t1OTip, t1OBend, t1OCurl, 0.054, 44.0, 20.8, 0.86, l1M, l1S, l1Sn, l1B);
    addShoot(uv, vec2(0.66,  0.11), vec2(0.40,  0.02),  0.018, -0.008, 0.044, 42.0, 22.4, 0.84, l1M, l1S, l1Sn, l1B);

    // Tier 2 compound bough + fanned V-sprays
    addShoot(uv, t2Root,  t2Tip,  t2Bend,  t2Curl,  0.062, 46.0, 24.1, 0.94, l1M, l1S, l1Sn, l1B);
    addShoot(uv, vec2(0.56, -0.09), vec2(0.22, -0.01), -0.022,  0.010, 0.048, 44.0, 26.6, 0.90, l1M, l1S, l1Sn, l1B);
    addShoot(uv, vec2(0.36, -0.11), vec2(0.14, -0.06), -0.014,  0.006, 0.040, 44.0, 28.2, 0.88, l1M, l1S, l1Sn, l1B);
    addShoot(uv, vec2(0.44, -0.12), vec2(0.14, -0.22),  0.022, -0.010, 0.048, 42.0, 30.3, 0.88, l1M, l1S, l1Sn, l1B);
    addShoot(uv, t2LRoot, t2LTip, t2LBend, t2LCurl, 0.058, 44.0, 32.9, 0.90, l1M, l1S, l1Sn, l1B);
    addShoot(uv, vec2(0.84, -0.12), vec2(0.54, -0.05), -0.018,  0.008, 0.048, 42.0, 34.5, 0.86, l1M, l1S, l1Sn, l1B);

    // Tier 3 lower compound boughs + lush grounding sprays
    addShoot(uv, t3URoot, t3UTip, t3UBend, t3UCurl, 0.050, 44.0, 36.1, 0.92, l1M, l1S, l1Sn, l1B);
    addShoot(uv, vec2(0.32, -0.30), vec2(0.06, -0.24), -0.016,  0.006, 0.042, 44.0, 37.8, 0.90, l1M, l1S, l1Sn, l1B);
    addShoot(uv, t3MRoot, t3MTip, t3MBend, t3MCurl, 0.060, 44.0, 39.4, 0.92, l1M, l1S, l1Sn, l1B);
    addShoot(uv, t3Root,  t3Tip,  t3Bend,  t3Curl,  0.064, 44.0, 41.8, 0.94, l1M, l1S, l1Sn, l1B);
    addShoot(uv, vec2(0.18, -0.43), vec2(-0.08, -0.39), -0.012,  0.005, 0.038, 44.0, 42.5, 0.90, l1M, l1S, l1Sn, l1B);
    addShoot(uv, vec2(0.68, -0.40), vec2(0.32, -0.30), -0.020,  0.008, 0.052, 42.0, 43.2, 0.88, l1M, l1S, l1Sn, l1B);
    addShoot(uv, vec2(0.94, -0.49), vec2(0.18, -0.49),  0.022, -0.008, 0.066, 42.0, 45.5, 0.90, l1M, l1S, l1Sn, l1B);
    addShoot(uv, vec2(1.02, -0.26), vec2(0.62, -0.33),  0.024, -0.010, 0.056, 42.0, 47.9, 0.90, l1M, l1S, l1Sn, l1B);

    // Soft cast shadow from Layer 1 boughs onto Layer 0 behind them
    float l1Sh = 0.0;
    l1Sh = max(l1Sh, shootShadow(uv, t1Root,  t1Tip,  t1Bend,  t1Curl,  0.058));
    l1Sh = max(l1Sh, shootShadow(uv, t2Root,  t2Tip,  t2Bend,  t2Curl,  0.062));
    l1Sh = max(l1Sh, shootShadow(uv, t2LRoot, t2LTip, t2LBend, t2LCurl, 0.058));
    l1Sh = max(l1Sh, shootShadow(uv, t3MRoot, t3MTip, t3MBend, t3MCurl, 0.060));
    l1Sh = max(l1Sh, shootShadow(uv, t3Root,  t3Tip,  t3Bend,  t3Curl,  0.066));

    // ---- LAYER 2: Crisp foreground tucking tips (lock hooks & edges into foliage) ----
    float l2M = 0.0, l2S = 0.0, l2Sn = 0.0, l2B = 0.0;
    // Passes right over Hero Ruby's hook on Tier 1
    addShoot(uv, vec2(0.84,  0.14), vec2(0.49,  0.118), 0.020, -0.008, 0.040, 48.0, 50.3, 1.00, l2M, l2S, l2Sn, l2B);
    // Passes right over Deep Gold's hook clasp + lightly kisses its right edge
    addShoot(uv, vec2(0.92,  0.055), vec2(0.65,  0.028), 0.016, -0.006, 0.038, 48.0, 51.8, 0.98, l2M, l2S, l2Sn, l2B);
    addShoot(uv, vec2(0.98,  0.01), vec2(0.75, -0.032), 0.018, -0.006, 0.038, 48.0, 52.7, 0.98, l2M, l2S, l2Sn, l2B);
    // Passes right over Hero Gold's hook on Tier 2
    addShoot(uv, vec2(0.62, -0.10), vec2(0.24, -0.116), 0.020, -0.008, 0.042, 48.0, 55.1, 1.00, l2M, l2S, l2Sn, l2B);
    // Passes over Deep Ruby's hook on Tier 2 lower-right
    addShoot(uv, vec2(0.94, -0.17), vec2(0.57, -0.194), 0.018, -0.008, 0.040, 46.0, 57.6, 0.98, l2M, l2S, l2Sn, l2B);
    // Passes over Low Ruby's hook on Tier 3 reaching shoot
    addShoot(uv, vec2(0.36, -0.295),vec2(0.03, -0.308), 0.014, -0.006, 0.038, 46.0, 60.2, 0.98, l2M, l2S, l2Sn, l2B);
    // Crisp lower foreground frosted tip sweeping over the bottom-right snow
    addShoot(uv, vec2(0.88, -0.43), vec2(0.32, -0.455), 0.020, -0.008, 0.048, 46.0, 62.8, 1.00, l2M, l2S, l2Sn, l2B);

    float allFoliage = clamp(max(max(l0M, l1M), l2M), 0.0, 1.0);

    // =========================================================================
    // TWO-DEPTH FAIRY LIGHTS: deep backlit interior bulbs + foreground garland
    // =========================================================================
    vec2 deepLights[6];
    deepLights[0] = vec2(0.66,  0.10);
    deepLights[1] = vec2(0.45,  0.02);
    deepLights[2] = vec2(0.76, -0.11);
    deepLights[3] = vec2(0.48, -0.25);
    deepLights[4] = vec2(0.74, -0.34);
    deepLights[5] = vec2(0.34, -0.42);

    float deepBounce = 0.0;
    vec3 deepGlowAcc = vec3(0.0);
    for (int i = 0; i < 6; i++) {
        float dl = length(uv - deepLights[i]);
        float tw = 0.92 + 0.08 * sin(t * (1.0 + float(i) * 0.22) + float(i) * 1.9);
        deepBounce += exp(-dl * dl / 0.016) * tw;
        vec3 dc = (i == 1 || i == 4) ? mixo(warmGold, vec3(1.0, 0.66, 0.28), 0.35) : warmGold;
        deepGlowAcc += dc * (exp(-dl / 0.052) * 0.32 + exp(-dl * dl / 0.00016) * 0.50) * tw;
    }

    vec2 fgLights[11];
    fgLights[0]  = vec2(0.70,  0.15);
    fgLights[1]  = vec2(0.43,  0.11);
    fgLights[2]  = vec2(0.78, -0.06);
    fgLights[3]  = vec2(0.39, -0.09);
    fgLights[4]  = vec2(0.16, -0.12);
    fgLights[5]  = vec2(0.75, -0.22);
    fgLights[6]  = vec2(0.46, -0.20);
    fgLights[7]  = vec2(0.24, -0.30);
    fgLights[8]  = vec2(0.60, -0.37);
    fgLights[9]  = vec2(0.28, -0.43);
    fgLights[10] = vec2(-0.08, -0.44);

    float fgBounce = 0.0;
    vec3 lightCore = vec3(0.0);
    vec3 lightHalo = vec3(0.0);
    float lightBrass = 0.0;
    for (int i = 0; i < 11; i++) {
        vec2 dv = uv - fgLights[i];
        float dl = length(dv);
        float tw = 0.90 + 0.10 * sin(t * (1.25 + float(i) * 0.23) + float(i) * 2.4);
        fgBounce += exp(-dl * dl / 0.010) * tw;
        // Crisp filament core + subtle 4-point optical diffraction glint + tungsten bloom
        float core = exp(-dl * dl / 0.000020) * tw;
        float starCross = (exp(-abs(dv.x) / 0.0020) * exp(-abs(dv.y) / 0.018)
                         + exp(-abs(dv.y) / 0.0020) * exp(-abs(dv.x) / 0.018)) * 0.22 * tw;
        float inner = exp(-dl / 0.019) * 0.40 * tw;
        float outer = exp(-dl / 0.072) * 0.12 * tw;
        vec3 bulbCol = (i == 2 || i == 6 || i == 9) ? mixo(warmGold, vec3(1.0, 0.64, 0.26), 0.30) : warmGold;
        lightCore += mixo(bulbCol, vec3(1.0), 0.84) * (core + starCross);
        lightHalo += bulbCol * (inner + outer);
        lightBrass = max(lightBrass, smoothstep(0.0052, 0.0026, length(dv - vec2(0.0, 0.0038))));
    }
    float totalBounce = fgBounce + deepBounce * 0.65;

    // Subtle catenary garland wire weaving behind Layer 2 foreground tips
    float wire = 0.0;
    wire = max(wire, smoothstep(0.0013, 0.0004, sdCatenary(uv, fgLights[1],  fgLights[0], 0.016)));
    wire = max(wire, smoothstep(0.0013, 0.0004, sdCatenary(uv, fgLights[4],  fgLights[3], 0.020)));
    wire = max(wire, smoothstep(0.0013, 0.0004, sdCatenary(uv, fgLights[3],  fgLights[2], 0.022)));
    wire = max(wire, smoothstep(0.0013, 0.0004, sdCatenary(uv, fgLights[6],  fgLights[5], 0.020)));
    wire = max(wire, smoothstep(0.0013, 0.0004, sdCatenary(uv, fgLights[7],  fgLights[8], 0.022)));
    wire = max(wire, smoothstep(0.0013, 0.0004, sdCatenary(uv, fgLights[10], fgLights[9], 0.018)));
    wire = max(wire, smoothstep(0.0013, 0.0004, sdCatenary(uv, fgLights[9],  fgLights[8], 0.020)));

    // =========================================================================
    // DARK NIGHT COMPOSITION (Strict back-to-front 3D compositing)
    // =========================================================================
    vec3 pineDeep = mixo(u_ga, pineMid, 0.14);
    vec3 barkDark = mixo(u_gb, u_c3, 0.25) * 0.44;
    vec3 snowDark = mixo(mixo(u_gb, u_star, 0.62), warmGold, clamp(totalBounce * 0.36, 0.0, 0.46));

    // 1. Sky + tight deep-right interior shadow + moonlit snowdrift
    vec3 canopyCol = mixo(u_ga, pineDeep, 0.85) + warmGold * deepBounce * 0.12;
    vec3 night = mix(sky, canopyCol, underCanopy * 0.86);

    float driftReach = smoothstep(-0.42, 0.28, uv.x);
    float driftLit = smoothstep(-0.52, -0.40, uv.y) * (0.58 + 0.42 * fbm3n(uv * 9.0 + 4.1));
    vec3 driftDark = mixo(mixo(u_ga, u_gb, 0.68), snowDark, (0.24 + 0.44 * driftLit + clamp(totalBounce * 0.24, 0.0, 0.32)) * driftReach);
    night = mix(night, driftDark, driftMask * smoothstep(-0.52, 0.08, uv.x));

    // 2. Layer 0 deep spruce sprays + warm backlit interior glow + Layer 1 shadow
    vec3 cL0 = shadePineDark(pineDeep, pineMid, warmGold, barkDark, snowDark, ornBounce * 0.5, l0S, l0Sn, l0B, deepBounce * 0.9, 0.66);
    night = mix(night, cL0, l0M);
    night += deepGlowAcc * (0.32 + 0.32 * underCanopy) * (1.0 - l1M * 0.64);
    night *= 1.0 - 0.38 * l1Sh * clamp(l0M + underCanopy * 0.5, 0.0, 1.0);

    // 3. Deep recessed ornaments tucked behind Layer 1 & Layer 2 boughs
    vec3 emitAcc = lightHalo * 0.44 + lightCore * 0.28 + deepGlowAcc * 0.16;
    addBaubleOrnament(uv, hookDeepLow, 0.043, 0.025, 0.03, 1.0, 0.0, 0.84,
                      goldChampagne, goldDeep, warmGold, warmGold, night, emitAcc);

    // 4. Layer 1 main sweeping boughs + subtle fairy wire behind Layer 2 tips
    vec3 cL1 = shadePineDark(pineDeep, pineMid, warmGold, barkDark, snowDark, ornBounce, l1S, l1Sn, l1B, totalBounce, 0.92);
    night = mix(night, cL1, l1M);
    night = mix(night, u_ga * 0.52, wire * allFoliage * 0.40);

    // 5. Mid & foreground gravity-hung ornaments (every hook anchored on a branch!)
    addBaubleOrnament(uv, hookDeepGold, 0.044, 0.031, -0.025, 1.0, 0.0, 0.90,
                      goldChampagne, goldDeep, warmGold, warmGold, night, emitAcc);
    addBaubleOrnament(uv, hookDeepRuby, 0.051, 0.035,  0.028, 2.0, 0.0, 0.92,
                      ruby, rubyDeep, warmGold, warmGold, night, emitAcc);
    addBaubleOrnament(uv, hookHeroRuby, 0.060, 0.043, -0.020, 0.0, 0.0, 1.00,
                      ruby, rubyDeep, warmGold, warmGold, night, emitAcc);
    addBaubleOrnament(uv, hookHeroGold, 0.056, 0.039,  0.024, 1.0, 0.0, 1.00,
                      goldChampagne, goldDeep, warmGold, warmGold, night, emitAcc);
    addBaubleOrnament(uv, hookLowRuby,  0.044, 0.028, -0.030, 0.0, 0.0, 0.96,
                      ruby, rubyDeep, warmGold, warmGold, night, emitAcc);

    // 6. Layer 2 crisp foreground spruce tips tucking ornament hooks into foliage
    vec3 cL2 = shadePineDark(pineDeep, pineMid, warmGold, barkDark, snowDark, ornBounce * 1.1, l2S, l2Sn, l2B, totalBounce * 1.1, 1.02);
    night = mix(night, cL2, l2M);

    // 7. Botanical holly clusters (deep glossy notched leaves + ruby berries) at 2 branch forks
    vec3 hLeafD = mixo(u_ga, pineMid, 0.22);
    vec3 hLeafL = mixo(pineMid, warmGold, 0.12);
    vec3 bHi = mixo(ruby, vec3(1.0), 0.82);

    // Fork 1 (mid-tier junction)
    addHollyLeaf(uv, vec2(0.48, -0.095),  2.55, 0.040, 0.0, hLeafD, hLeafL, night);
    addHollyLeaf(uv, vec2(0.48, -0.095), -1.05, 0.036, 0.0, hLeafD, hLeafL, night);
    addBerry(uv, vec2(0.478, -0.093), 0.0086, ruby, rubyDeep, bHi, warmGold, night);
    addBerry(uv, vec2(0.494, -0.102), 0.0078, ruby, rubyDeep, bHi, warmGold, night);
    addBerry(uv, vec2(0.474, -0.108), 0.0074, ruby, rubyDeep, bHi, warmGold, night);

    // Fork 2 (lower-center junction)
    addHollyLeaf(uv, vec2(0.35, -0.35),  0.42, 0.042, 0.0, hLeafD, hLeafL, night);
    addHollyLeaf(uv, vec2(0.35, -0.35),  2.35, 0.038, 0.0, hLeafD, hLeafL, night);
    addBerry(uv, vec2(0.348, -0.348), 0.0088, ruby, rubyDeep, bHi, warmGold, night);
    addBerry(uv, vec2(0.365, -0.357), 0.0080, ruby, rubyDeep, bHi, warmGold, night);
    addBerry(uv, vec2(0.344, -0.364), 0.0075, ruby, rubyDeep, bHi, warmGold, night);

    // 8. Foreground warm fairy light bulbs & glow
    night += lightCore * 0.92 + lightHalo * 0.44;

    // 9. Multi-depth snowfall across the winter night
    float snowFar  = snowField(uv, 18.0, 0.13, 0.030, 0.020, vec2(0.02 * t, 0.05 * t));
    float snowMid  = snowField(uv,  9.2, 0.09, 0.026, 0.013, vec2(-0.015 * t + 3.1, 0.08 * t + 1.7));
    float snowNear = snowField(uv,  4.2, 0.05, 0.032, 0.026, vec2(0.03 * t + 7.4, 0.12 * t + 5.2));
    float snowAmt = clamp(snowFar * 0.26 + snowMid * 0.44 + snowNear * 0.30, 0.0, 0.85);
    night = mix(night, mixo(u_star, vec3(1.0), 0.52), snowAmt * 0.54);

    nightN = grey(night, u_desat * 0.28) * u_gain;
    emitN = min(emitAcc, warmGold * 0.90 + 0.05);

    // =========================================================================
    // LIGHT CUT: frosted Nordic botanical winter morning on warm parchment
    // =========================================================================
    dawnN = vec3(0.0);
    if (wantDawn) {
        vec3 paper = dawnBase;
        float sunWash = gauss(length(uv - vec2(-0.42, 0.28)) / 0.98);
        paper = mixo(paper, mixo(u_c3, vec3(1.0), 0.74), sunWash * 0.28);
        paper = mixo(paper, mixo(u_c4, vec3(1.0), 0.84), smoothstep(-0.35, 0.45, uv.y) * 0.11);
        // Subtle sunlit bokeh behind the boughs (no muddy canopy fog blob!)
        vec3 bgBokehL = bokehField(uv, 3.0, 0.32, 0.15, 0.28, 0.080, 0.12, vec2(1.9, -0.6),
                                   mixo(u_c3, vec3(1.0), 0.45), mixo(u_c1, vec3(1.0), 0.55), mixo(u_c2, vec3(1.0), 0.55), 0.65, 0.20);
        float bkL = clamp(length(bgBokehL) * 0.20 * bokehZone, 0.0, 0.22);
        paper = mixo(paper, mixo(u_c3, vec3(1.0), 0.72), clamp(treeAura * 0.14 + bkL, 0.0, 0.28));

        vec3 driftLight = mixo(dawnBase, vec3(1.0), 0.80);
        paper = mix(paper, driftLight, driftMask * 0.82);

        vec3 pineDarkInk  = mixo(u_c2, vec3(0.05, 0.14, 0.09), 0.44);
        vec3 pineLightInk = mixo(u_c2, u_c3, 0.16);
        vec3 snowLight    = mixo(dawnBase, vec3(1.0), 0.90);
        vec3 goldL        = mixo(u_c3, vec3(0.90, 0.70, 0.24), 0.40);
        vec3 goldLDeep    = mixo(goldL, vec3(0.36, 0.22, 0.04), 0.60);
        vec3 rubyL        = mixo(u_c1, vec3(0.74, 0.07, 0.14), 0.42);
        vec3 rubyLDeep    = mixo(rubyL, vec3(0.18, 0.02, 0.04), 0.62);
        vec3 warmL        = mixo(goldL, vec3(1.0), 0.48);

        // 1. Tight right-edge deep interior shadow (strictly behind Layer 0 boughs)
        vec3 canopyLight = mixo(u_c2, vec3(0.06, 0.15, 0.10), 0.54);
        paper = mix(paper, canopyLight, underCanopy * smoothstep(0.45, 0.78, uv.x) * 0.58);

        // 2. Layer 0 deep spruce sprays + Layer 1 soft cast shadow
        vec3 dL0 = shadePineLight(pineDarkInk, pineLightInk, goldL, snowLight, ornBounce * 0.35, l0S, l0Sn, l0B, deepBounce * 0.5, 0.70);
        paper = mix(paper, dL0, l0M);
        paper *= 1.0 - 0.24 * l1Sh * l0M;

        // 3. Deep recessed ornament
        vec3 dummyEmit = vec3(0.0);
        addBaubleOrnament(uv, hookDeepLow, 0.043, 0.025, 0.03, 1.0, 1.0, 0.86,
                          goldL, goldLDeep, goldL, warmL, paper, dummyEmit);

        // 4. Layer 1 main sweeping boughs + delicate wire
        vec3 dL1 = shadePineLight(pineDarkInk, pineLightInk, goldL, snowLight, ornBounce * 0.6, l1S, l1Sn, l1B, totalBounce, 0.95);
        paper = mix(paper, dL1, l1M);
        paper = mix(paper, vec3(0.14, 0.20, 0.15), wire * allFoliage * 0.34);

        // 5. Mid & foreground gravity-hung ornaments
        addBaubleOrnament(uv, hookDeepGold, 0.044, 0.031, -0.025, 1.0, 1.0, 0.92,
                          goldL, goldLDeep, goldL, warmL, paper, dummyEmit);
        addBaubleOrnament(uv, hookDeepRuby, 0.051, 0.035,  0.028, 2.0, 1.0, 0.94,
                          rubyL, rubyLDeep, goldL, warmL, paper, dummyEmit);
        addBaubleOrnament(uv, hookHeroRuby, 0.060, 0.043, -0.020, 0.0, 1.0, 1.00,
                          rubyL, rubyLDeep, goldL, warmL, paper, dummyEmit);
        addBaubleOrnament(uv, hookHeroGold, 0.056, 0.039,  0.024, 1.0, 1.0, 1.00,
                          goldL, goldLDeep, goldL, warmL, paper, dummyEmit);
        addBaubleOrnament(uv, hookLowRuby,  0.044, 0.028, -0.030, 0.0, 1.0, 0.98,
                          rubyL, rubyLDeep, goldL, warmL, paper, dummyEmit);

        // 6. Layer 2 crisp foreground spruce tips tucking hooks cleanly into foliage
        vec3 dL2 = shadePineLight(pineDarkInk, pineLightInk, goldL, snowLight, ornBounce * 0.7, l2S, l2Sn, l2B, totalBounce, 1.04);
        paper = mix(paper, dL2, l2M);

        // 7. Botanical holly clusters (deep glossy evergreen leaves, not bright stickers)
        vec3 hLeafLD = mixo(pineDarkInk, vec3(0.04, 0.12, 0.07), 0.42);
        vec3 hLeafLL = mixo(pineDarkInk, u_c2, 0.62);
        vec3 dHi = mixo(rubyL, vec3(1.0), 0.84);

        addHollyLeaf(uv, vec2(0.48, -0.095),  2.55, 0.040, 1.0, hLeafLD, hLeafLL, paper);
        addHollyLeaf(uv, vec2(0.48, -0.095), -1.05, 0.036, 1.0, hLeafLD, hLeafLL, paper);
        addBerry(uv, vec2(0.478, -0.093), 0.0086, rubyL, rubyLDeep, dHi, warmL, paper);
        addBerry(uv, vec2(0.494, -0.102), 0.0078, rubyL, rubyLDeep, dHi, warmL, paper);
        addBerry(uv, vec2(0.474, -0.108), 0.0074, rubyL, rubyLDeep, dHi, warmL, paper);

        addHollyLeaf(uv, vec2(0.35, -0.35),  0.42, 0.042, 1.0, hLeafLD, hLeafLL, paper);
        addHollyLeaf(uv, vec2(0.35, -0.35),  2.35, 0.038, 1.0, hLeafLD, hLeafLL, paper);
        addBerry(uv, vec2(0.348, -0.348), 0.0088, rubyL, rubyLDeep, dHi, warmL, paper);
        addBerry(uv, vec2(0.365, -0.357), 0.0080, rubyL, rubyLDeep, dHi, warmL, paper);
        addBerry(uv, vec2(0.344, -0.364), 0.0075, rubyL, rubyLDeep, dHi, warmL, paper);

        // 8. Warm golden micro-bulbs with tiny brass sockets standing out cleanly on pine
        paper = mix(paper, goldLDeep, lightBrass * allFoliage * 0.72);
        vec3 goldGlint = mixo(goldL, vec3(1.0), 0.68);
        vec3 warmAmber = mixo(goldL, vec3(1.0, 0.76, 0.24), 0.60);
        paper = mix(paper, warmAmber, clamp(length(lightHalo) * 0.30 * (0.30 + 0.70 * allFoliage), 0.0, 0.56));
        paper = mix(paper, goldGlint, clamp(length(lightCore) * 0.88, 0.0, 0.90));

        // 9. Delicate bright snowfall
        paper = mix(paper, vec3(1.0), snowAmt * (0.42 + 0.48 * allFoliage));
        dawnN = paper;
    }
}
