/* A stand-in libEGL for render-wallpapers' crate test: every EGL and GL
 * entry point art::gl looks up, doing no rendering. It writes what it was
 * given to $FAKE_GL_LOG, one line a call that matters (shader sources with
 * their newlines as \n, each uniform by name, each draw and read), and
 * glReadPixels hands back a picture made from the uniforms:
 *   red   = 20 + 200 * u_theme
 *   green = 8 + 16 * u_look
 *   blue  = 200 on GL's first row (the bottom one), 50 on every other
 * so the test can tell which render, flipped or not, went into which file.
 * Built by the test with `cc -shared -fPIC`; it needs only libc. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef void *P;

static FILE *logf_(void) {
    static FILE *f;
    if (!f) {
        const char *p = getenv("FAKE_GL_LOG");
        f = fopen(p ? p : "/dev/null", "a");
        if (!f) f = fopen("/dev/null", "a");
        setvbuf(f, NULL, _IOLBF, 0);
    }
    return f;
}

/* ---- EGL ---- */
int eglGetError(void) { return 0x3000; }
unsigned eglInitialize(P d, int *ma, int *mi) { (void)d; if (ma) *ma = 1; if (mi) *mi = 5; return 1; }
unsigned eglChooseConfig(P d, const int *a, P *cfg, int n, int *got) {
    (void)d; (void)a;
    if (cfg && n > 0) *cfg = (P)3;
    if (got) *got = 1;
    return 1;
}
unsigned eglBindAPI(unsigned api) { fprintf(logf_(), "eglBindAPI 0x%x\n", api); return 1; }
P eglCreateContext(P d, P c, P s, const int *a) { (void)d; (void)c; (void)s; (void)a; fprintf(logf_(), "eglCreateContext\n"); return (P)4; }
unsigned eglMakeCurrent(P d, P a, P b, P c) { (void)d; (void)a; (void)b; (void)c; return 1; }
static unsigned eglQueryDevicesEXT(int max, P *dev, int *num) { if (max > 0 && dev) dev[0] = (P)1; if (num) *num = 1; return 1; }
static P eglGetPlatformDisplayEXT(unsigned plat, P dev, const int *a) { (void)plat; (void)dev; (void)a; return (P)2; }

/* ---- GL ---- */
#define NU 8
static const char *unames[NU] = {"u_resolution", "u_time", "u_theme", "u_look", 0, 0, 0, 0};
static float uval[NU][3];
static unsigned next_id = 1;
static int rb_w, rb_h;

static unsigned glGetError(void) { return 0; }
static void glGetIntegerv(unsigned what, int *v) {
    if (what == 0x84E8) v[0] = 16384;               /* GL_MAX_RENDERBUFFER_SIZE */
    else if (what == 0x0D3A) { v[0] = 16384; v[1] = 16384; } /* GL_MAX_VIEWPORT_DIMS */
    else v[0] = 0;
}
static unsigned glCreateShader(unsigned kind) { (void)kind; return next_id++; }
static void glShaderSource(unsigned id, int n, const char *const *s, const int *len) {
    FILE *f = logf_();
    fprintf(f, "source %u ", id);
    for (int i = 0; i < n; i++) {
        size_t l = len && len[i] >= 0 ? (size_t)len[i] : strlen(s[i]);
        for (size_t j = 0; j < l; j++) {
            char c = s[i][j];
            if (c == '\n') fputs("\\n", f);
            else if (c == '\\') fputs("\\\\", f);
            else fputc(c, f);
        }
    }
    fputc('\n', f);
}
static void glCompileShader(unsigned id) { (void)id; }
static void glGetShaderiv(unsigned id, unsigned what, int *v) { (void)id; *v = what == 0x8B81 ? 1 : 0; }
static void glGetShaderInfoLog(unsigned id, int max, int *len, char *buf) { (void)id; (void)buf; (void)max; if (len) *len = 0; }
static void glDeleteShader(unsigned id) { (void)id; }
static unsigned glCreateProgram(void) { return next_id++; }
static void glAttachShader(unsigned p, unsigned s) { (void)p; (void)s; }
static void glLinkProgram(unsigned p) { fprintf(logf_(), "link %u\n", p); }
static void glGetProgramiv(unsigned p, unsigned what, int *v) { (void)p; *v = what == 0x8B82 ? 1 : 0; }
static void glGetProgramInfoLog(unsigned p, int max, int *len, char *buf) { (void)p; (void)buf; (void)max; if (len) *len = 0; }
static void glUseProgram(unsigned p) { fprintf(logf_(), "use %u\n", p); }
static int glGetUniformLocation(unsigned p, const char *name) {
    (void)p;
    for (int i = 0; i < NU && unames[i]; i++)
        if (strcmp(unames[i], name) == 0) return i;
    fprintf(logf_(), "no uniform %s\n", name);
    return -1;
}
static int glGetAttribLocation(unsigned p, const char *name) { (void)p; return strcmp(name, "in_pos") == 0 ? 0 : -1; }
static void glUniform1f(int l, float a) {
    if (l < 0 || l >= NU || !unames[l]) return;
    uval[l][0] = a;
    fprintf(logf_(), "uniform %s %g\n", unames[l], a);
}
static void glUniform2f(int l, float a, float b) {
    if (l < 0 || l >= NU || !unames[l]) return;
    uval[l][0] = a; uval[l][1] = b;
    fprintf(logf_(), "uniform %s %g %g\n", unames[l], a, b);
}
static void glUniform3f(int l, float a, float b, float c) {
    if (l < 0 || l >= NU || !unames[l]) return;
    uval[l][0] = a; uval[l][1] = b; uval[l][2] = c;
    fprintf(logf_(), "uniform %s %g %g %g\n", unames[l], a, b, c);
}
static void gen(int n, unsigned *ids) { for (int i = 0; i < n; i++) ids[i] = next_id++; }
static void glGenBuffers(int n, unsigned *ids) { gen(n, ids); }
static void glBindBuffer(unsigned t, unsigned id) { (void)t; (void)id; }
static void glBufferData(unsigned t, long size, const void *d, unsigned u) {
    (void)t; (void)u;
    const float *f = d;
    if (size == 24) fprintf(logf_(), "buffer %g %g %g %g %g %g\n", f[0], f[1], f[2], f[3], f[4], f[5]);
}
static void glGenVertexArrays(int n, unsigned *ids) { gen(n, ids); }
static void glBindVertexArray(unsigned id) { (void)id; }
static void glVertexAttribPointer(unsigned i, int s, unsigned t, unsigned char n, int st, const void *p) { (void)i; (void)s; (void)t; (void)n; (void)st; (void)p; }
static void glEnableVertexAttribArray(unsigned i) { (void)i; }
static void glGenRenderbuffers(int n, unsigned *ids) { gen(n, ids); }
static void glBindRenderbuffer(unsigned t, unsigned id) { (void)t; (void)id; }
static void glRenderbufferStorage(unsigned t, unsigned fmt, int w, int h) { (void)t; if (fmt == 0x8051) { rb_w = w; rb_h = h; } }
static void glDeleteRenderbuffers(int n, const unsigned *ids) { (void)n; (void)ids; }
static void glGenFramebuffers(int n, unsigned *ids) { gen(n, ids); }
static void glBindFramebuffer(unsigned t, unsigned id) { (void)t; (void)id; }
static void glFramebufferRenderbuffer(unsigned a, unsigned b, unsigned c, unsigned d) { (void)a; (void)b; (void)c; (void)d; }
static unsigned glCheckFramebufferStatus(unsigned t) { (void)t; return 0x8CD5; }
static void glDeleteFramebuffers(int n, const unsigned *ids) { (void)n; (void)ids; }
static void glDrawBuffers(int n, const unsigned *b) { (void)n; (void)b; }
static void glReadBuffer(unsigned b) { (void)b; }
static void glViewport(int x, int y, int w, int h) { fprintf(logf_(), "viewport %d %d %d %d\n", x, y, w, h); }
static void glClearColor(float r, float g, float b, float a) { (void)r; (void)g; (void)b; (void)a; }
static void glClearDepth(double d) { (void)d; }
static void glClear(unsigned m) { (void)m; }
static void glDrawArrays(unsigned mode, int first, int count) { fprintf(logf_(), "draw %u %d %d\n", mode, first, count); }
static void glPixelStorei(unsigned what, int v) { (void)what; (void)v; }
static void glReadPixels(int x, int y, int w, int h, unsigned fmt, unsigned type, void *out) {
    fprintf(logf_(), "read %d %d %d %d 0x%x 0x%x (renderbuffer %dx%d)\n", x, y, w, h, fmt, type, rb_w, rb_h);
    unsigned char *p = out;
    unsigned char r = (unsigned char)(20.0f + 200.0f * uval[2][0] + 0.5f);
    unsigned char g = (unsigned char)(8.0f + 16.0f * uval[3][0] + 0.5f);
    for (int row = 0; row < h; row++)
        for (int col = 0; col < w; col++) {
            *p++ = r;
            *p++ = g;
            *p++ = row == 0 ? 200 : 50;
        }
}
static void glFinish(void) {}

#define E(f) {#f, (P)f}
static const struct { const char *name; P fn; } table[] = {
    E(eglQueryDevicesEXT), E(eglGetPlatformDisplayEXT),
    E(glGetError), E(glGetIntegerv), E(glCreateShader), E(glShaderSource), E(glCompileShader),
    E(glGetShaderiv), E(glGetShaderInfoLog), E(glDeleteShader), E(glCreateProgram), E(glAttachShader),
    E(glLinkProgram), E(glGetProgramiv), E(glGetProgramInfoLog), E(glUseProgram), E(glGetUniformLocation),
    E(glGetAttribLocation), E(glUniform1f), E(glUniform2f), E(glUniform3f), E(glGenBuffers), E(glBindBuffer),
    E(glBufferData), E(glGenVertexArrays), E(glBindVertexArray), E(glVertexAttribPointer),
    E(glEnableVertexAttribArray), E(glGenRenderbuffers), E(glBindRenderbuffer), E(glRenderbufferStorage),
    E(glDeleteRenderbuffers), E(glGenFramebuffers), E(glBindFramebuffer), E(glFramebufferRenderbuffer),
    E(glCheckFramebufferStatus), E(glDeleteFramebuffers), E(glDrawBuffers), E(glReadBuffer), E(glViewport),
    E(glClearColor), E(glClearDepth), E(glClear), E(glDrawArrays), E(glPixelStorei), E(glReadPixels),
    E(glFinish),
};

P eglGetProcAddress(const char *name) {
    for (size_t i = 0; i < sizeof table / sizeof table[0]; i++)
        if (strcmp(table[i].name, name) == 0) return table[i].fn;
    fprintf(logf_(), "no entry point %s\n", name);
    return NULL;
}

/* the test checks this is the library it loaded */
const char fake_egl_marker[] = "pulsar fake EGL";
