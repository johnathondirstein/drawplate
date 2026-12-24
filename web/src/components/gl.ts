/**
 * The 3D drawing itself, straight on WebGL 2: colors, a little matrix math, a few shapes, and one
 * small renderer with one soft shadow. It knows nothing about printers. A shape is plain data until
 * it is added, so everything that builds one can also run where there is no screen.
 */

export type Vec = readonly [number, number, number];

/* Colors */

const toLinear = (c: number) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
const toScreen = (c: number) => (c <= 0.0031308 ? c * 12.92 : 1.055 * c ** (1 / 2.4) - 0.055);
/** "#RRGGBB" as three numbers from 0 to 255. */
export const bytes = (hex: string): Vec => {
  const n = parseInt(hex.slice(1, 7), 16);
  return [n >> 16, (n >> 8) & 255, n & 255];
};
export const toHex = (rgb: readonly number[]) =>
  '#' + rgb.map((c) => Math.round(Math.max(0, Math.min(255, c))).toString(16).padStart(2, '0')).join('');
/** The same color as amounts of light, which is what gets added up and mixed. */
export const light = (hex: string, times = 1): Vec => {
  const [r, g, b] = bytes(hex);
  return [toLinear(r / 255) * times, toLinear(g / 255) * times, toLinear(b / 255) * times];
};
/** Part of the way from one color to another, mixed as light. */
export function between(from: string, to: string, t: number) {
  const a = light(from),
    b = light(to);
  return toHex(a.map((v, i) => toScreen(v + (b[i] - v) * t) * 255));
}

/* Vectors and matrices. A matrix is sixteen numbers, column by column. */

export const dot = (a: Vec, b: Vec) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
export const cross = (a: Vec, b: Vec): Vec => [
  a[1] * b[2] - a[2] * b[1],
  a[2] * b[0] - a[0] * b[2],
  a[0] * b[1] - a[1] * b[0],
];
export const along = (p: Vec, d: Vec, t: number): Vec => [p[0] + d[0] * t, p[1] + d[1] * t, p[2] + d[2] * t];
export const unit = (v: Vec): Vec => along([0, 0, 0], v, 1 / (Math.hypot(...v) || 1));

export type Matrix = Float32Array;
function times(a: Matrix, b: Matrix): Matrix {
  const m = new Float32Array(16);
  for (let c = 0; c < 4; c++)
    for (let r = 0; r < 4; r++)
      for (let k = 0; k < 4; k++) m[c * 4 + r] += a[k * 4 + r] * b[c * 4 + k];
  return m;
}
/** The world as seen from `eye`, with these three directions to the right, up and back. */
const seen = (eye: Vec, x: Vec, y: Vec, z: Vec): Matrix =>
  new Float32Array([
    x[0], y[0], z[0], 0, x[1], y[1], z[1], 0, x[2], y[2], z[2], 0,
    -dot(x, eye), -dot(y, eye), -dot(z, eye), 1,
  ]);

export type Camera = { view: Matrix; eye: Vec };
/** Near things look larger. `tan` is half the height of the picture at distance 1, and `shift` moves it. */
export function perspective(
  eye: Vec, x: Vec, y: Vec, z: Vec,
  tan: number, aspect: number, near: number, far: number, shift: readonly [number, number],
): Camera {
  const lens = new Float32Array(16);
  lens[0] = 1 / (tan * aspect);
  lens[5] = 1 / tan;
  lens[8] = -shift[0];
  lens[9] = -shift[1];
  lens[10] = (far + near) / (near - far);
  lens[11] = -1;
  lens[14] = (2 * far * near) / (near - far);
  return { view: times(lens, seen(eye, x, y, z)), eye };
}
/** Everything the same size, however far away. This is how the sun sees the plate. */
function orthographic(low: readonly number[], high: readonly number[], x: Vec, y: Vec, z: Vec): Matrix {
  const lens = new Float32Array(16);
  for (let i = 0; i < 3; i++) {
    const side = i === 2 ? -1 : 1;
    lens[i * 5] = (side * 2) / (high[i] - low[i]);
    lens[12 + i] = (-side * (high[i] + low[i])) / (high[i] - low[i]);
  }
  lens[15] = 1;
  return times(lens, seen([0, 0, 0], x, y, z));
}

/** The space something takes up. */
export class Box {
  min = { x: Infinity, y: Infinity, z: Infinity };
  max = { x: -Infinity, y: -Infinity, z: -Infinity };
  isEmpty() {
    return this.max.x < this.min.x;
  }
  add(x: number, y: number, z: number) {
    const { min, max } = this;
    if (x < min.x) min.x = x;
    if (y < min.y) min.y = y;
    if (z < min.z) min.z = z;
    if (x > max.x) max.x = x;
    if (y > max.y) max.y = y;
    if (z > max.z) max.z = z;
    return this;
  }
  clone() {
    const copy = new Box();
    copy.min = { ...this.min };
    copy.max = { ...this.max };
    return copy;
  }
  corners(): Vec[] {
    const { min, max } = this;
    return [0, 1, 2, 3, 4, 5, 6, 7].map((i) => [
      i & 1 ? max.x : min.x, i & 2 ? max.y : min.y, i & 4 ? max.z : min.z,
    ]);
  }
  size(): Vec {
    const { min, max } = this;
    return [max.x - min.x, max.y - min.y, max.z - min.z];
  }
  center(): Vec {
    const { min, max } = this;
    return [(min.x + max.x) / 2, (min.y + max.y) / 2, (min.z + max.z) / 2];
  }
}

/* Shapes */

export type Shape = {
  /** Three numbers a corner. */
  at: Float32Array;
  /** Which way the surface faces, four bytes a corner. */
  turn?: Int8Array;
  /** Its own color, four bytes a corner. */
  tint?: Uint8Array;
  /** Copies of the shape stretched along moves: x0, y0, x1, y1, height, width and four bytes of color. */
  runs?: ArrayBuffer;
  lines?: boolean;
};
export const RUN_BYTES = 28;

/** Collects triangles with a direction for every corner. */
export class Solid {
  private at: number[] = [];
  private turn: number[] = [];
  triangle(corners: readonly Vec[], turns: readonly Vec[]) {
    corners.forEach((p, i) => {
      this.at.push(...p);
      this.turn.push(...unit(turns[i] ?? turns[0]).map((n) => Math.round(n * 127)), 0);
    });
  }
  /** Four corners in a row around the edge, seen from outside against the clock. */
  quad([a, b, c, d]: readonly Vec[], [na, nb = na, nc = na, nd = na]: readonly Vec[]) {
    this.triangle([a, b, c], [na, nb, nc]);
    this.triangle([a, c, d], [na, nc, nd]);
  }
  /** A box with round edges. */
  slab(size: Vec, [x, y, z]: Vec, r: number) {
    const half = size.map((s) => s / 2);
    const steps = 3;
    const marks = (h: number) => {
      const ease = Array.from({ length: steps + 1 }, (_, i) => (i * r) / steps);
      return [...ease.map((e) => e - h), ...ease.map((e) => h - r + e)];
    };
    const corner = (p: number[]): [Vec, Vec] => {
      const inner = p.map((v, i) => Math.max(r - half[i], Math.min(half[i] - r, v)));
      const n = unit(p.map((v, i) => v - inner[i]) as unknown as Vec);
      return [along([inner[0] + x, inner[1] + y, inner[2] + z], n, r), n];
    };
    for (let k = 0; k < 3; k++)
      for (const side of [1, -1]) {
        const u = (k + 1) % 3,
          v = (k + 2) % 3;
        const us = marks(half[u]),
          vs = marks(half[v]);
        const spot = (i: number, j: number) => {
          const p = [0, 0, 0];
          p[k] = side * half[k];
          p[u] = us[i];
          p[v] = vs[j];
          return corner(p);
        };
        for (let i = 0; i + 1 < us.length; i++)
          for (let j = 0; j + 1 < vs.length; j++) {
            const ring = [spot(i, j), spot(i + 1, j), spot(i + 1, j + 1), spot(i, j + 1)];
            if (side < 0) ring.reverse();
            this.quad(ring.map((c) => c[0]), ring.map((c) => c[1]));
          }
      }
    return this;
  }
  /** Turns an outline of [radius, height], from the bottom up, around the upright axis. */
  lathe(outline: readonly (readonly [number, number])[], sides: number) {
    for (let j = 0; j + 1 < outline.length; j++) {
      const [r0, y0] = outline[j],
        [r1, y1] = outline[j + 1];
      for (let i = 0; i < sides; i++) {
        const [s, t] = [i, i + 1].map((n) => (n * 2 * Math.PI) / sides);
        const spot = (r: number, y: number, a: number): Vec => [r * Math.cos(a), y, r * Math.sin(a)];
        const out = (a: number) => spot(y1 - y0, r0 - r1, a);
        this.quad([spot(r0, y0, s), spot(r1, y1, s), spot(r1, y1, t), spot(r0, y0, t)], [out(s), out(s), out(t), out(t)]);
      }
    }
    return this;
  }
  shape(): Shape {
    return { at: new Float32Array(this.at), turn: new Int8Array(this.turn) };
  }
}

/** A flat sheet at one height. */
export const sheet = (x0: number, z0: number, x1: number, z1: number, y: number): Shape =>
  ((s) => (s.quad([[x0, y, z1], [x1, y, z1], [x1, y, z0], [x0, y, z0]], [[0, 1, 0]]), s.shape()))(new Solid());

/**
 * A round bead lying along x: half a ball at each end, stretched to the move by the graphics card.
 * With tens of thousands of them on the plate each one is a pixel wide, and `fine` can be off.
 */
export function bead(fine: boolean): Shape {
  const sides = fine ? 10 : 6;
  // How far each ring sits toward its own end. The two in the middle are the straight part.
  const rings = fine ? [-1, -0.7, -0.001, 0.001, 0.7, 1] : [-1, -0.001, 0.001, 1];
  const at: number[] = [];
  const spot = (x: number, i: number) => {
    const a = ((i + 0.5) * 2 * Math.PI) / sides,
      r = Math.sqrt(1 - x * x);
    return [x, Math.cos(a) * r, Math.sin(a) * r];
  };
  for (let j = 0; j + 1 < rings.length; j++)
    for (let i = 0; i < sides; i++) {
      const [a, b] = [spot(rings[j], i), spot(rings[j + 1], i)],
        [c, d] = [spot(rings[j + 1], i + 1), spot(rings[j], i + 1)];
      if (rings[j + 1] < 1) at.push(...a, ...c, ...b);
      if (rings[j] > -1) at.push(...a, ...d, ...c);
    }
  return { at: new Float32Array(at) };
}

/** Which way each triangle faces, the same at its three corners. */
export function facets(at: Float32Array): Int8Array {
  const turn = new Int8Array((at.length / 3) * 4);
  for (let i = 0, o = 0; i < at.length; i += 9, o += 12) {
    const ax = at[i + 3] - at[i], ay = at[i + 4] - at[i + 1], az = at[i + 5] - at[i + 2],
      bx = at[i + 6] - at[i], by = at[i + 7] - at[i + 1], bz = at[i + 8] - at[i + 2];
    const x = ay * bz - az * by, y = az * bx - ax * bz, z = ax * by - ay * bx,
      k = 127 / (Math.hypot(x, y, z) || 1);
    for (let v = 0; v < 12; v += 4) {
      turn[o + v] = Math.round(x * k);
      turn[o + v + 1] = Math.round(y * k);
      turn[o + v + 2] = Math.round(z * k);
    }
  }
  return turn;
}

/** The edges where a surface bends by more than about 32 degrees, and the ones it ends at. */
export function creases(at: Float32Array): Float32Array {
  // Corners closer than 0.005 mm are the same corner. The three together still fit one number.
  const ids = new Map<number, number>();
  const cell = (v: number) => (Math.round(v * 200) + 65536) & 131071;
  const corner = (i: number) => {
    const key = (cell(at[i]) * 131072 + cell(at[i + 1])) * 131072 + cell(at[i + 2]);
    let id = ids.get(key);
    if (id === undefined) ids.set(key, (id = ids.size));
    return id;
  };
  const open = new Map<number, { a: number; b: number; n: Vec }>();
  const out: number[] = [];
  const draw = (a: number, b: number) => out.push(at[a], at[a + 1], at[a + 2], at[b], at[b + 1], at[b + 2]);
  const bend = Math.cos((32 * Math.PI) / 180);
  for (let i = 0; i < at.length; i += 9) {
    const spots = [i, i + 3, i + 6],
      id = spots.map(corner);
    if (id[0] === id[1] || id[1] === id[2] || id[2] === id[0]) continue;
    const from = (n: number): Vec => [at[n] - at[i], at[n + 1] - at[i + 1], at[n + 2] - at[i + 2]];
    const n = unit(cross(from(i + 3), from(i + 6)));
    for (let k = 0; k < 3; k++) {
      const next = (k + 1) % 3;
      // The triangle on the other side runs along the same edge the other way.
      const back = id[next] * 67108864 + id[k];
      const other = open.get(back);
      if (other) {
        if (dot(n, other.n) <= bend) draw(other.a, other.b);
        open.delete(back);
      } else open.set(id[k] * 67108864 + id[next], { a: spots[k], b: spots[next], n });
    }
  }
  for (const { a, b } of open.values()) draw(a, b);
  return new Float32Array(out);
}

/* Drawing */

type Value = number | readonly number[] | Float32Array;
/** One thing on the stage. Anything in it can change between two pictures, except its shape. */
export type Item = {
  shape: Shape;
  /**
   * lit is a surface in the light. cut is one with its top sliced off, filled where it was solid. bead
   * is a run of printed moves, bench is the plate, and flat is a plain color that no light changes.
   */
  kind: 'lit' | 'cut' | 'bead' | 'bench' | 'flat';
  /** solid hides what is behind it. glass lets it through. over is glass drawn in front of everything. */
  coat?: 'solid' | 'glass' | 'over';
  /** Lower numbers are drawn first. */
  order?: number;
  /** What the drawing programs below read: uBase is the color, uSkin is roughness and metal. */
  u: Record<string, Value>;
  /** A picture to lay over it. */
  map?: HTMLCanvasElement;
  hidden?: boolean;
  /** The space it takes up, for things that cast a shadow. */
  casts?: Box;
  /** Which of two surfaces in the same place wins: the one with more. */
  lift?: number;
  /** Left out where a cut is filled, because the fill hides whatever is under it. */
  onSkin?: boolean;
  /** Closed, so its far side never shows. */
  closed?: boolean;
  /** Which runs to draw. All of them when left out. */
  range?: { first: number; count: number };
};
/** The light on the whole stage. The first lamp is the sun, which casts the shadow. */
export type Look = { lamps: { from: Vec; light: Vec }[]; sky: Vec; ground: Vec; air: Vec };
export const LAMPS = 6;
const SHADOW = 2048;

const RESTING = {
  uAt: [0, 0, 0, 1], uCut: [0, 0, 0, 1], uCore: [0, 0, 0], uSkin: [0.6, 0], uGlow: [0, 0, 0],
  uAlpha: 1, uFade: 0, uNear: 0, uMapBox: [0, 0, 0, 0], uTall: 0.18, uInk: [0, 0], uLine: [0, 0, 0], uGrip: [0, 0, 0, 0],
};

const HEAD = `#version 300 es
precision highp float;precision highp int;
vec3 toLight(vec3 c){return mix(c/12.92,pow((c+.055)/1.055,vec3(2.4)),step(.04045,c));}
vec3 toScreen(vec3 c){c=clamp(c,0.,1.);return mix(c*12.92,1.055*pow(c,vec3(1./2.4))-.055,step(.0031308,c));}
`;
const VERTEX = `
layout(location=0)in vec3 aAt;
layout(location=2)in vec4 aTint;
uniform mat4 uView;
uniform vec4 uAt;
out vec3 vAt,vTurn,vTint;
#ifdef BEAD
layout(location=1)in vec4 aRun;
layout(location=3)in vec2 aFit;
uniform float uTall;
void main(){
vec2 d=aRun.zw-aRun.xy,e=aAt.x>0.?aRun.zw:aRun.xy;
float l=length(d),h=aFit.y*.5;
d=l>1e-5?d/l:vec2(1,0);
vec3 x=vec3(d.x,0,-d.y),z=vec3(d.y,0,d.x);
vAt=vec3(e.x,aFit.x+aAt.y*uTall,-e.y)+(x*aAt.x+z*aAt.z)*h+uAt.xyz;
vTurn=(x*aAt.x+z*aAt.z)/h+vec3(0,aAt.y/uTall,0);
#else
layout(location=1)in vec4 aTurn;
uniform float uNear;
void main(){
vAt=aAt*uAt.w+uAt.xyz;
vTurn=aTurn.xyz;
#endif
vTint=toLight(aTint.rgb);
gl_Position=uView*vec4(vAt,1);
#ifndef BEAD
gl_Position.z-=uNear*gl_Position.w;
#endif
}`;
const CUT = `uniform vec4 uCut;
void cut(){if(dot(uCut.xyz,vAt)+uCut.w<0.)discard;}
`;
const DEPTH = `in vec3 vAt;
${CUT}void main(){cut();}`;
const FLAT = `in vec3 vAt,vTint;
${CUT}uniform vec3 uBase;uniform vec4 uAt,uMapBox;uniform float uAlpha,uFade;uniform sampler2D uMap;
out vec4 o;
void main(){
cut();
o=vec4(toScreen(vTint*uBase),uAlpha);
if(uFade>0.)o.a*=pow(max(0.,1.-length(vAt.xz-uAt.xz)/(uFade*uAt.w)),1.4);
if(uMapBox.z>0.)o=texture(uMap,(vAt.xz-uMapBox.xy)/uMapBox.zw)*vec4(1,1,1,uAlpha);
}`;
/**
 * Light on a surface: the lamps with a soft shadow from the first one, the sky, and three bright
 * panels around the plate, whose reflections are worked out instead of painted into a picture.
 */
const LIT = `in vec3 vAt,vTurn,vTint;
${CUT}
uniform vec3 uBase,uEye,uGlow,uCore,uSky,uGround,uAir,uFrom[${LAMPS}],uLamp[${LAMPS}];
uniform vec2 uSkin,uSoft;uniform float uAlpha,uBias;
uniform mat4 uSun;
uniform highp sampler2DShadow uShade;
out vec4 o;
const float PI=3.14159265;
float sun(vec3 n){
if(uSoft.x<=0.)return 1.;
vec3 q=(uSun*vec4(vAt+n*uBias,1)).xyz*.5+.5;
if(any(lessThan(q,vec3(0)))||any(greaterThan(q,vec3(1))))return 1.;
float a=6.2832*fract(52.9829*fract(dot(gl_FragCoord.xy,vec2(.06711,.00584)))),s=0.;
for(int i=0;i<14;i++){float t=a+float(i)*2.39996;s+=texture(uShade,vec3(q.xy+vec2(cos(t),sin(t))*sqrt((float(i)+.5)/14.)*uSoft,q.z));}
return s/14.;
}
vec3 panel(vec3 d,float l,float w,vec3 n,vec3 r,float k,out vec3 shine){
float p=6.2832/w,s=k+p;
shine=vec3(l*k/s*exp(k*p/s*(dot(r,d)-1.)));
return vec3(l*w/PI*max(dot(n,d),0.));
}
vec3 neutral(vec3 c){
float x=min(c.r,min(c.g,c.b));c-=x<.08?x-6.25*x*x:.04;
float p=max(c.r,max(c.g,c.b));
if(p<.76)return c;
float n=1.-.0576/(p+.24-.76);
return mix(vec3(n),c*n/p,1./(.15*(p-n)+1.));
}
#ifdef BENCH
uniform vec2 uInk;uniform vec3 uLine;uniform vec4 uGrip;uniform sampler2D uMap;
float hash(vec2 p){return fract(sin(dot(p,vec2(12.9898,78.233)))*43758.5453);}
float noise(vec2 p){vec2 i=floor(p),f=p-i;f*=f*(3.-2.*f);return mix(mix(hash(i),hash(i+vec2(1,0)),f.x),mix(hash(i+vec2(0,1)),hash(i+1.),f.x),f.y);}
float rule(vec2 p,vec2 f,float gap,float w){vec2 c=clamp((max(vec2(w),f)*.5-abs(fract(p/gap+.5)-.5)*gap)/f+.5,0.,1.);return max(c.x,c.y);}
vec3 bench(vec3 base){
vec2 p=vec2(vAt.x,-vAt.z),f=max(fwidth(p),1e-4);
float g=max(f.x,f.y),near=clamp(1.3-g*1.8,0.,1.);
base*=1.+(noise(p*.045)-.5)*.07+((noise(p*2.1)-.5)*.18+(noise(p*5.3)-.5)*.26)*near;
vec2 q=abs(p-uGrip.xy)-uGrip.zw,m=min(p,270.-p);
float rim=clamp((max(.34,g)-min(m.x,m.y))/g+.5,0.,1.);
float ink=max(rule(p,f,10.,.2)*uInk.x,max(rule(p,f,50.,.34),rim)*uInk.y);
float dash=clamp((max(.5,g)*.5-abs(max(q.x,q.y)))/g+.5,0.,1.)*step(fract((q.x>q.y?p.y:p.x)/5.),.58);
ink=max(ink,dash*uInk.y*1.6);
ink=max(ink,texture(uMap,vec2(p.x/270.,1.-p.y/16.875)).a*.85*step(p.y,16.8));
return mix(base,uLine,ink*step(-.01,p.y));
}
#endif
void main(){
cut();
vec3 v=normalize(uEye-vAt),n=normalize(vTurn),base=vTint*uBase;
#ifdef CUTAWAY
if(!gl_FrontFacing){
base=mix(base,uCore,.26);
vec3 p=mix(uEye,vAt,(uEye.y-uCut.w)/(uEye.y-vAt.y));
float s=(p.x-p.z)/2.6,f=max(fwidth(s),1e-4);
base*=1.-.3*clamp((.1-abs(fract(s)-.5))/f+.5,0.,1.)*clamp(1.6-f*3.,0.,1.);
o=vec4(toScreen(base),uAlpha);return;
}
#endif
if(!gl_FrontFacing)n=-n;
#ifdef BENCH
base=bench(base);
#endif
float k=uSkin.x*uSkin.x,kk=k*k,nv=max(dot(n,v),1e-3);
vec3 f0=mix(vec3(.04),base,uSkin.y),kd=base*(1.-uSkin.y),c=uGlow;
for(int i=0;i<${LAMPS};i++){
float nl=dot(n,uFrom[i]);
if(nl<=0.||uLamp[i].g<=0.)continue;
if(i==0)nl*=sun(n);
vec3 h=normalize(uFrom[i]+v);
float nh=max(dot(n,h),0.),d=nh*nh*(kk-1.)+1.,j=k*.5;
vec3 fr=f0+(1.-f0)*pow(1.-max(dot(v,h),0.),5.);
c+=uLamp[i]*nl*(kd/PI+fr*(kk/(PI*d*d)*.25/((nl*(1.-j)+j)*(nv*(1.-j)+j))));
}
vec3 r=reflect(-v,n),a,b,e;
float w=.5/max(kk,1e-3);
vec3 soft=uAir+panel(vec3(-.7396,.5753,.3493),5.,.557,n,r,w,a)+panel(vec3(.5832,.2916,-.7582),5.,.299,n,r,w,b)+panel(vec3(0,1,0),6.,.404,n,r,w,e);
soft=soft*.8+mix(uGround,uSky,n.y*.5+.5)/PI;
#ifdef BEAD
soft*=.76+.24*n.y;
#endif
vec4 z=uSkin.x*vec4(-1,-.0275,-.572,.022)+vec4(1,.0425,1.04,-.04);
float y=min(z.x*z.x,exp2(-9.28*nv))*z.x+z.y;
c+=kd*soft+(uAir+a+b+e)*.8*(f0*(z.z-1.04*y)+z.w+1.04*y);
o=vec4(toScreen(neutral(c)),uAlpha);
}`;

type Program = { id: WebGLProgram; set: (values: Record<string, Value>) => void };

/** Throws when WebGL 2 is missing, so the page can draw the plate another way. */
export function stage(canvas: HTMLCanvasElement) {
  const context = canvas.getContext('webgl2', { alpha: true, antialias: true, stencil: true });
  if (!context) throw new Error('WebGL 2 unavailable');
  const gl = context;

  const sources = {
    lit: ['', LIT], cut: ['#define CUTAWAY\n', LIT], bead: ['#define BEAD\n', LIT], bench: ['#define BENCH\n', LIT],
    flat: ['', FLAT], depth: ['', DEPTH], beadDepth: ['#define BEAD\n', DEPTH],
  } as const;
  // All of them are handed over before the first is asked about, so the browser can build them at once.
  const built = Object.entries(sources).map(([name, [define, body]]) => {
    const id = gl.createProgram();
    for (const [type, text] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, body]] as const) {
      const part = gl.createShader(type)!;
      gl.shaderSource(part, HEAD + define + text);
      gl.compileShader(part);
      gl.attachShader(id, part);
      gl.deleteShader(part);
    }
    gl.linkProgram(id);
    return { name, id };
  });
  const programs = Object.fromEntries(built.map(({ name, id }) => [name, ready(name, id)])) as Record<keyof typeof sources, Program>;

  function ready(name: string, id: WebGLProgram): Program {
    if (!gl.getProgramParameter(id, gl.LINK_STATUS)) {
      const why = gl.getAttachedShaders(id)?.map((s) => gl.getShaderInfoLog(s)).join('') ?? '';
      throw new Error(`The ${name} drawing program did not start. ${gl.getProgramInfoLog(id) ?? ''} ${why}`);
    }
    gl.useProgram(id);
    const puts = new Map<string, (v: Value) => void>();
    for (let i = gl.getProgramParameter(id, gl.ACTIVE_UNIFORMS) - 1; i >= 0; i--) {
      const { name: full, type } = gl.getActiveUniform(id, i)!;
      const at = gl.getUniformLocation(id, full);
      if (type === gl.SAMPLER_2D || type === gl.SAMPLER_2D_SHADOW) {
        gl.uniform1i(at, type === gl.SAMPLER_2D ? 1 : 0);
        continue;
      }
      puts.set(full.replace('[0]', ''), (value) => {
        const v = value as number | Float32Array;
        if (typeof v === 'number') gl.uniform1f(at, v);
        else if (type === gl.FLOAT_VEC2) gl.uniform2fv(at, v);
        else if (type === gl.FLOAT_VEC3) gl.uniform3fv(at, v);
        else if (type === gl.FLOAT_VEC4) gl.uniform4fv(at, v);
        else gl.uniformMatrix4fv(at, false, v);
      });
    }
    return {
      id,
      set(values) {
        for (const key in values) puts.get(key)?.(values[key]);
      },
    };
  }

  /* What each item keeps on the graphics card */

  type Kept = { array: WebGLVertexArrayObject; buffers: WebGLBuffer[]; runs?: WebGLBuffer; first: number; map?: WebGLTexture };
  const kept = new Map<Item, Kept>();
  let items: Item[] = [];
  const sharp = gl.getExtension('EXT_texture_filter_anisotropic');
  // A surface with no color of its own is white, and takes the color it is given.
  gl.vertexAttrib4f(2, 1, 1, 1, 1);

  function buffer(data: AllowSharedBufferSource) {
    const id = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, id);
    gl.bufferData(gl.ARRAY_BUFFER, data, gl.STATIC_DRAW);
    return id;
  }
  function attribute(index: number, size: number, type: number, stride = 0, offset = 0, each = 0) {
    gl.enableVertexAttribArray(index);
    gl.vertexAttribPointer(index, size, type, type !== gl.FLOAT, stride, offset);
    gl.vertexAttribDivisor(index, each);
  }
  /** Reads the runs from one of them on, so a single layer needs no copy of its own. */
  function aim(keep: Kept, first: number) {
    keep.first = first;
    gl.bindBuffer(gl.ARRAY_BUFFER, keep.runs!);
    const from = first * RUN_BYTES;
    attribute(1, 4, gl.FLOAT, RUN_BYTES, from, 1);
    attribute(3, 2, gl.FLOAT, RUN_BYTES, from + 16, 1);
    attribute(2, 4, gl.UNSIGNED_BYTE, RUN_BYTES, from + 24, 1);
  }
  function keep({ shape, map }: Item): Kept {
    const array = gl.createVertexArray();
    gl.bindVertexArray(array);
    const made: Kept = { array, buffers: [buffer(shape.at)], first: 0 };
    attribute(0, 3, gl.FLOAT);
    if (shape.turn) {
      made.buffers.push(buffer(shape.turn));
      attribute(1, 4, gl.BYTE);
    }
    if (shape.tint) {
      made.buffers.push(buffer(shape.tint));
      attribute(2, 4, gl.UNSIGNED_BYTE);
    }
    if (shape.runs) {
      made.runs = buffer(shape.runs);
      made.buffers.push(made.runs);
      aim(made, 0);
    }
    if (map) {
      made.map = gl.createTexture();
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, made.map);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, gl.RGBA, gl.UNSIGNED_BYTE, map);
      gl.generateMipmap(gl.TEXTURE_2D);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      if (sharp) gl.texParameterf(gl.TEXTURE_2D, sharp.TEXTURE_MAX_ANISOTROPY_EXT, 8);
    }
    return made;
  }
  function free(item: Item) {
    const k = kept.get(item);
    if (!k) return;
    kept.delete(item);
    gl.deleteVertexArray(k.array);
    for (const b of k.buffers) gl.deleteBuffer(b);
    if (k.map) gl.deleteTexture(k.map);
  }
  function shape(item: Item) {
    const k = kept.get(item)!;
    const { at, runs, lines } = item.shape;
    const count = item.range?.count ?? (runs ? runs.byteLength / RUN_BYTES : 1);
    if (count <= 0 || !at.length) return;
    gl.bindVertexArray(k.array);
    const first = item.range?.first ?? 0;
    if (runs && k.first !== first) aim(k, first);
    const mode = lines ? gl.LINES : gl.TRIANGLES;
    if (runs) gl.drawArraysInstanced(mode, 0, at.length / 3, count);
    else if (lines && item.range) gl.drawArrays(mode, first, count);
    else gl.drawArrays(mode, 0, at.length / 3);
  }

  /* The shadow of the first lamp */

  const shade = gl.createTexture(),
    room = gl.createFramebuffer();
  gl.activeTexture(gl.TEXTURE0);
  gl.bindTexture(gl.TEXTURE_2D, shade);
  gl.texStorage2D(gl.TEXTURE_2D, 1, gl.DEPTH_COMPONENT24, SHADOW, SHADOW);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.bindFramebuffer(gl.FRAMEBUFFER, room);
  gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, shade, 0);
  gl.drawBuffers([gl.NONE]);
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);

  /** The sun looks only at what casts a shadow, so a small print gets all of the shadow's detail. */
  function castShadow(from: Vec): Record<string, Value> {
    const casting = items.filter((i) => i.casts && !i.hidden && i.range?.count !== 0);
    if (!casting.length) return { uSoft: [0, 0] };
    const x = unit(cross([0, 1, 0], from)),
      y = cross(from, x);
    const low = [Infinity, Infinity, Infinity],
      high = [-Infinity, -Infinity, -Infinity];
    for (const p of casting.flatMap((i) => i.casts!.corners()))
      [x, y, from].forEach((axis, i) => {
        low[i] = Math.min(low[i], dot(axis, p) - 2);
        high[i] = Math.max(high[i], dot(axis, p) + 2);
      });
    // Far enough back to reach the plate, wherever the lowest part of the print is.
    low[2] -= 400;
    const sun = orthographic(low, high, x, y, from);
    gl.bindFramebuffer(gl.FRAMEBUFFER, room);
    gl.viewport(0, 0, SHADOW, SHADOW);
    gl.enable(gl.DEPTH_TEST);
    gl.depthMask(true);
    gl.disable(gl.CULL_FACE);
    gl.disable(gl.BLEND);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    gl.enable(gl.POLYGON_OFFSET_FILL);
    gl.polygonOffset(1.5, 3);
    for (const item of casting) {
      const program = item.shape.runs ? programs.beadDepth : programs.depth;
      gl.useProgram(program.id);
      program.set({ ...RESTING, ...item.u, uView: sun });
      shape(item);
    }
    gl.disable(gl.POLYGON_OFFSET_FILL);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    const [w, h] = [high[0] - low[0], high[1] - low[1]];
    const soft = 0.75;
    return { uSun: sun, uSoft: [soft / w, soft / h], uBias: 0.05 + (1.5 * Math.max(w, h)) / SHADOW };
  }
  let shadow: Record<string, Value> | undefined;

  return {
    /** Puts things on the stage, and returns what takes them off again. */
    add(more: Item[]) {
      for (const item of more) kept.set(item, keep(item));
      const place = (i: Item) => i.order ?? ((i.coat ?? 'solid') === 'solid' ? 0 : 1);
      items = [...items, ...more].sort((a, b) => place(a) - place(b));
      return () => {
        items = items.filter((i) => !more.includes(i));
        more.forEach(free);
      };
    },
    /** What stands on the plate moved or changed, so its shadow is drawn again. */
    updateShadows() {
      shadow = undefined;
    },
    draw(camera: Camera, look: Look) {
      if (gl.isContextLost()) return;
      const off: Vec = [0, 0, 0];
      const lamps = Array.from({ length: LAMPS }, (_, i) => look.lamps[i]);
      shadow ??= castShadow(unit(look.lamps[0].from));
      const frame: Record<string, Value> = {
        ...shadow, uView: camera.view, uEye: camera.eye, uSky: look.sky, uGround: look.ground, uAir: look.air,
        uFrom: lamps.flatMap((l) => (l ? unit(l.from) : off)), uLamp: lamps.flatMap((l) => l?.light ?? off),
      };
      gl.viewport(0, 0, canvas.width, canvas.height);
      gl.depthMask(true);
      gl.clearColor(0, 0, 0, 0);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT | gl.STENCIL_BUFFER_BIT);
      gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      const turn = (what: number, on: boolean) => (on ? gl.enable(what) : gl.disable(what));
      const begun = new Set<Program>();
      for (const item of items) {
        if (item.hidden) continue;
        const program = programs[item.kind],
          coat = item.coat ?? 'solid';
        gl.useProgram(program.id);
        if (!begun.has(program)) program.set(frame);
        begun.add(program);
        program.set(RESTING);
        program.set(item.u);
        turn(gl.BLEND, coat !== 'solid');
        turn(gl.DEPTH_TEST, coat !== 'over');
        turn(gl.CULL_FACE, !!item.closed);
        turn(gl.POLYGON_OFFSET_FILL, !!item.lift);
        if (item.lift) gl.polygonOffset(-item.lift, -item.lift);
        // Looking into a cut, an inside wall comes first exactly where the part was solid. Those
        // pixels get the fill, and are marked.
        const cut = item.kind === 'cut';
        turn(gl.STENCIL_TEST, cut || !!item.onSkin);
        gl.stencilFunc(cut ? gl.ALWAYS : gl.NOTEQUAL, 1, 1);
        gl.stencilOpSeparate(gl.FRONT, gl.KEEP, gl.KEEP, cut ? gl.ZERO : gl.KEEP);
        gl.stencilOpSeparate(gl.BACK, gl.KEEP, gl.KEEP, cut ? gl.REPLACE : gl.KEEP);
        gl.depthMask(coat === 'solid');
        const map = kept.get(item)!.map;
        if (map) {
          gl.activeTexture(gl.TEXTURE1);
          gl.bindTexture(gl.TEXTURE_2D, map);
        }
        shape(item);
      }
    },
    stop() {
      [...kept.keys()].forEach(free);
      items = [];
      for (const { id } of built) gl.deleteProgram(id);
      gl.deleteTexture(shade);
      gl.deleteFramebuffer(room);
      // A browser allows only a few 3D views at once. This one is given back now, not some time later,
      // unless the same canvas is about to be used again.
      setTimeout(() => {
        if (!canvas.isConnected) gl.getExtension('WEBGL_lose_context')?.loseContext();
      });
    },
  };
}
export type Stage = ReturnType<typeof stage>;
