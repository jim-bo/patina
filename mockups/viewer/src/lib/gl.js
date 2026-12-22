// Draws the slide with WebGL: a whole-slide picture plus one sharp area,
// with channels coloured and ranged live. Stands in for the Rust canvas.
import { DATA, SLIDES, MARKERS } from "./state.svelte.js";

const VS = `#version 300 es
in vec2 p; out vec2 s; uniform vec4 box; uniform vec2 px;
void main(){ s = box.xy + (p*.5+.5)*vec2(1.,1.)*box.zw; s.y = box.y + (.5-p.y*.5)*box.w; gl_Position = vec4(p,0.,1.); }`;
const HEAD = `#version 300 es
precision highp float; precision highp sampler2DArray; in vec2 s; out vec4 o;
uniform vec2 size; uniform vec4 part; uniform vec3 bg;
bool out_(vec2 u){ return u.x<0.||u.y<0.||u.x>1.||u.y>1.; }`;
const FS_IF = `${HEAD}
uniform sampler2DArray W, D; uniform vec3 col[12]; uniform vec2 rng[12]; uniform float has[12]; uniform float hasD[12];
void main(){ vec2 u=s/size, v=(s-part.xy)/part.zw; bool inD=!out_(v); vec3 c=vec3(0.);
 for(int i=0;i<12;i++){ if(has[i]<.5) continue; float t=texture(W,vec3(u,float(i))).r;
  float d=texture(D,vec3(v,float(i))).r; if(inD&&hasD[i]>.5) t=d; t=t*t;
  c+=col[i]*clamp((t-rng[i].x)/max(1e-5,rng[i].y-rng[i].x),0.,1.); }
 o=vec4(out_(u)?bg:c,1.); }`;
const FS_RGB = `${HEAD}
uniform sampler2D W, D; uniform float hasW, hasD; uniform vec3 adj;
void main(){ vec2 u=s/size, v=(s-part.xy)/part.zw; vec3 a=texture(W,u).rgb, b=texture(D,v).rgb;
 vec3 c=(!out_(v)&&hasD>.5)?b:a; c=pow(clamp((c-.5)*adj.y+.5+adj.x,0.,1.),vec3(1./adj.z));
 o=vec4((out_(u)||hasW<.5)?bg:c,1.); }`;

const hex = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16) / 255);

export function makeGL(canvas, onload) {
  const gl = canvas.getContext("webgl2", { antialias: false, alpha: false, preserveDrawingBuffer: false });
  if (!gl) return null;
  const small = matchMedia("(pointer: coarse)").matches;
  const prog = (fs) => {
    const p = gl.createProgram();
    for (const [t, src] of [[gl.VERTEX_SHADER, VS], [gl.FRAGMENT_SHADER, fs]]) {
      const s = gl.createShader(t); gl.shaderSource(s, src); gl.compileShader(s); gl.attachShader(p, s);
      if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) console.error(gl.getShaderInfoLog(s));
    }
    gl.bindAttribLocation(p, 0, "p"); gl.linkProgram(p);
    const u = {};
    return { p, u: (n) => (u[n] ??= gl.getUniformLocation(p, n)) };
  };
  const P = { if: prog(FS_IF), rgb: prog(FS_RGB) };
  const buf = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  gl.enableVertexAttribArray(0); gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);

  const params = (T) => {
    gl.texParameteri(T, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR); gl.texParameteri(T, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(T, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE); gl.texParameteri(T, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  };
  const image = async (f) => {
    const b = await (await fetch(DATA + f)).blob();
    const im = await createImageBitmap(b, { colorSpaceConversion: "none" });
    if (!small || im.width < 1500) return im;
    return createImageBitmap(im, { resizeWidth: im.width >> 1, resizeHeight: im.height >> 1, resizeQuality: "medium" });
  };
  let arrays = null, busy = 0;
  const ch = MARKERS.map(() => ({ w: 0, d: 0, asked: false }));
  const div = small ? 2 : 1;
  function ensureArrays() {
    if (arrays) return;
    const mk = (w, h) => {
      const t = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D_ARRAY, t);
      gl.texStorage3D(gl.TEXTURE_2D_ARRAY, Math.floor(Math.log2(Math.max(w, h))) + 1, gl.R8, w, h, 12); params(gl.TEXTURE_2D_ARRAY); return t;
    };
    arrays = { w: mk(Math.floor(2273 / div), Math.floor(3297 / div)), d: mk(2560 / div, 3200 / div) };
  }
  let mip = {};
  function put(which, i, im) {
    gl.bindTexture(gl.TEXTURE_2D_ARRAY, arrays[which]);
    gl.texSubImage3D(gl.TEXTURE_2D_ARRAY, 0, 0, 0, i, im.width, im.height, 1, gl.RED, gl.UNSIGNED_BYTE, im); im.close?.();
    clearTimeout(mip[which]);
    mip[which] = setTimeout(() => { gl.bindTexture(gl.TEXTURE_2D_ARRAY, arrays[which]); gl.generateMipmap(gl.TEXTURE_2D_ARRAY); ch.forEach((c) => { if (c[which] === 1) c[which] = 2; }); onload(busy); }, 60);
    ch[i][which] = 1;
  }
  const job = (p) => { busy++; onload(busy); p.catch((e) => console.warn("Patina mockup:", e)).finally(() => { busy--; onload(busy); }); };
  function wantChannel(i) {
    if (ch[i].asked) return; ch[i].asked = true; ensureArrays();
    job(image(`if-${MARKERS[i]}.webp`).then((im) => put("w", i, im)).then(() => image(`ifd-${MARKERS[i]}.webp`)).then((im) => put("d", i, im)));
  }
  const rgb = {};
  function wantRgb(s) {
    if (rgb[s.id]) return rgb[s.id];
    const r = (rgb[s.id] = { w: null, d: null });
    const tex = (im) => {
      const t = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, t);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, im); params(gl.TEXTURE_2D); gl.generateMipmap(gl.TEXTURE_2D); im.close?.(); onload(busy); return t;
    };
    job(image(s.whole).then((im) => { r.w = tex(im); return image(s.part); }).then((im) => { r.d = tex(im); }));
    return r;
  }

  return {
    clear() { gl.disable(gl.SCISSOR_TEST); gl.viewport(0, 0, canvas.width, canvas.height); gl.clearColor(0.03, 0.035, 0.04, 1); gl.clear(gl.COLOR_BUFFER_BIT); },
    /// Draw slide `s` into the device-pixel box, showing `clip` of it.
    draw(s, view, box, clip, dpr, channels, adjust) {
      const [x, y, w, h] = box, H = canvas.height;
      gl.enable(gl.SCISSOR_TEST); gl.scissor(clip[0], H - clip[1] - clip[3], clip[2], clip[3]); gl.viewport(x, H - y - h, w, h);
      const k = view.z * dpr, p = P[s.kind]; gl.useProgram(p.p);
      gl.uniform4f(p.u("box"), view.x - w / 2 / k, view.y - h / 2 / k, w / k, h / k);
      gl.uniform2f(p.u("size"), s.w, s.h); gl.uniform4f(p.u("part"), ...s.detail); gl.uniform3f(p.u("bg"), ...hex(s.bg));
      gl.uniform1i(p.u("W"), 0); gl.uniform1i(p.u("D"), 1);
      if (s.kind === "if") {
        ensureArrays();
        channels.forEach((c, i) => {
          if (c.on) wantChannel(i);
          const span = c.hi - c.lo;
          gl.uniform3f(p.u(`col[${i}]`), ...hex(c.color)); gl.uniform2f(p.u(`rng[${i}]`), (c.min - c.lo) / span, (c.max - c.lo) / span);
          gl.uniform1f(p.u(`has[${i}]`), c.on && ch[i].w === 2 ? 1 : 0); gl.uniform1f(p.u(`hasD[${i}]`), ch[i].d === 2 ? 1 : 0);
        });
        gl.activeTexture(gl.TEXTURE0); gl.bindTexture(gl.TEXTURE_2D_ARRAY, arrays.w); gl.activeTexture(gl.TEXTURE1); gl.bindTexture(gl.TEXTURE_2D_ARRAY, arrays.d);
      } else {
        const r = wantRgb(s);
        gl.uniform1f(p.u("hasW"), r.w ? 1 : 0); gl.uniform1f(p.u("hasD"), r.d ? 1 : 0); gl.uniform3f(p.u("adj"), adjust.brightness, adjust.contrast, adjust.gamma);
        gl.activeTexture(gl.TEXTURE0); gl.bindTexture(gl.TEXTURE_2D, r.w); gl.activeTexture(gl.TEXTURE1); gl.bindTexture(gl.TEXTURE_2D, r.d ?? r.w);
      }
      gl.drawArrays(gl.TRIANGLES, 0, 3); gl.activeTexture(gl.TEXTURE0);
    },
  };
}
