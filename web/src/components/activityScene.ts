// A small mechanical version of the Drawplate mark, projected onto a single 2D
// surface so a check never steals a WebGL context from a real plate, including
// on browsers with WebGL disabled. It runs while a file is being checked, so it
// brings no 3D library with it.
export function animateLayers(canvas: HTMLCanvasElement, compact: boolean) {
  const ctx = canvas.getContext('2d');
  if (!ctx) return;
  // Orthographic projection needs just the camera's right and up axes.
  let right = [1, 0, 0];
  let up = [0, 1, 0];
  const scale = canvas.width / 300;
  const tau = 2 * Math.PI;
  const point = (x: number, y: number, z: number): [number, number] => [
    150 + x * right[0] + y * right[1] + z * right[2],
    110 - (x * up[0] + y * up[1] + z * up[2]),
  ];
  function path(points: [number, number][]) {
    const trace = new Path2D();
    trace.moveTo(...points[0]);
    for (let i = 1; i < points.length; i++) trace.lineTo(...points[i]);
    return trace;
  }
  function line(p: Path2D, ink: string, width: number) {
    ctx!.strokeStyle = ink;
    ctx!.lineWidth = width;
    ctx!.stroke(p);
  }
  function fill(p: Path2D, ink: string | CanvasGradient) {
    ctx!.fillStyle = ink;
    ctx!.fill(p);
  }
  function square(y: number, r: number) {
    const p = path([point(-r, y, -r), point(r, y, -r), point(r, y, r), point(-r, y, r)]);
    p.closePath();
    return p;
  }
  function layer(y: number, d: number, r: number, palette: string[]) {
    const front = path([point(-r,y,r), point(r,y,r), point(r,y-d,r), point(-r,y-d,r)]);
    const side = path([point(r,y,-r), point(r,y,r), point(r,y-d,r), point(r,y-d,-r)]);
    const top = square(y,r);
    const surface = ctx!.createLinearGradient(56, 42, 241, 154);
    surface.addColorStop(0, palette[0]);
    surface.addColorStop(1, palette[1]);
    fill(front, palette[2]);
    fill(side, palette[3]);
    line(front, palette[2], 1.8);
    line(side, palette[3], 1.8);
    fill(top, surface);
    line(top, palette[1], 1.4);
    line(path([point(-r,y,r), point(r,y,r), point(r,y,-r)]), palette[4], 1);
  }
  const start = performance.now();
  let frame = 0, last = -Infinity;
  function paint(time: number) {
    if (!ctx) return;
    frame = requestAnimationFrame(paint);
    if (time - last < 1000 / 32) return;
    last = time;
    const phase = (time - start) * tau / 2650;
    const angle = Math.PI / 4 + 0.125 * Math.sin(phase);
    const spread = 0.5 - Math.cos(phase + 1.25) / 2;
    const lift = 21 + spread * 16;
    // The camera circles the plate 440 out and this high. Right is level, and up is eye cross right.
    const height = 211 + 18 * Math.cos(phase);
    const far = Math.hypot(440, height);
    const sin = Math.sin(angle), cos = Math.cos(angle);
    right = [cos, 0, -sin];
    up = [(-height * sin) / far, 440 / far, (-height * cos) / far];
    ctx.setTransform(scale, 0, 0, scale, 0, 0);
    ctx.clearRect(0, 0, 300, 220);
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    const shade = ctx.createRadialGradient(150, 0, 5, 150, 0, 126);
    shade.addColorStop(0, 'rgba(14,16,18,.25)');
    shade.addColorStop(1, 'rgba(14,16,18,0)');
    ctx.save();
    ctx.translate(0, 166);
    ctx.scale(1, 0.4);
    ctx.fillStyle = shade;
    ctx.fillRect(18, -130, 264, 260);
    ctx.restore();
    layer(-lift, 9, 77, ['#585d61','#303438','#191b1d','#0c0d10','#838a93']);
    line(square(-lift + 0.8,68),'#999c9e',0.8);
    const mid = 3 - spread * 2;
    layer(mid, 7, 68, ['#6fe3cf','#17b8a0','#0e8f7c','#0a6d5f','#a9f2e5']);
    if (!compact) for (let x = -64; x < 67; x += 4) {
      line(path([point(x,mid,-67),point(x,mid,67)]),'rgba(10,109,95,.45)',1);
    }
    const top = lift + 11;
    layer(top, 11, 73, ['#ffffff','#dfe3e8','#a2a8b0','#80868e','#ffffff']);
    const sweep = 56 * Math.sin(phase + 0.4);
    if (!compact) {
      line(square(top,62),'#b9bec6',1.15);
      for (let i = -48; i <= 48; i += 12) {
        line(path([point(i,top,-61),point(i,top,61)]),'#cbd0d7',0.75);
        line(path([point(-61,top,i),point(61,top,i)]),'#cbd0d7',0.75);
      }
      for (let i = 0; i < 4; i++) {
        const x = i * 14 - 21;
        line(path([point(x, -lift-4.4, 77),point(x+5,-lift-4.4,77)]), i===1?'#2ccdb5':'#a2a8b0',2.2);
      }
    }
    const beam = path([point(sweep,top,-60),point(sweep,top,60)]);
    line(beam,'rgba(44,205,181,.16)',10);
    line(beam,'#17b8a0',compact ? 9 : 2.2);
    const current = point(sweep,top,54*Math.sin(phase*3));
    ctx.beginPath();
    ctx.arc(...current,compact?8:4.2,0,tau);
    ctx.fillStyle='#0a6d5f';
    ctx.fill();
    ctx.beginPath();
    ctx.arc(...current,compact?5:2.5,0,tau);
    ctx.fillStyle='#fff';
    ctx.fill();
    if (!canvas.hasAttribute('data-painted')) canvas.setAttribute('data-painted','');
  }
  paint(start);
  return () => {
    cancelAnimationFrame(frame);
    canvas.removeAttribute('data-painted');
  };
}
