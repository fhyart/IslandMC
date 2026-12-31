// Живой фон: готовые слои света (луна, окна, гирлянда) + сияние, снег, дым и рябь в шейдере.
const FS = `#version 300 es
precision highp float;
uniform sampler2D moon, warm, xmas, depth; uniform vec2 res, eye; uniform float t, snow, dim, mono, lights, north; uniform vec2 css; uniform vec4 gr[NGL]; uniform vec2 gp[NGL]; uniform vec3 chim[CHN]; out vec4 o;
float h1(vec2 p){ vec3 q=fract((p.xyx+.317)*.1031); q+=dot(q,q.yzx+33.33); return fract((q.x+q.y)*q.z); }
float ns(vec2 p){ vec2 i=floor(p),f=fract(p); f=f*f*(3.-2.*f); return mix(mix(h1(i),h1(i+vec2(1,0)),f.x),mix(h1(i+vec2(0,1)),h1(i+1.),f.x),f.y); }
vec3 dec(vec3 c){ return pow(c,vec3(2.6))*4.; }
vec3 aurora(vec2 p){ // p: x 0..1.8, y вверх от горизонта
  float w=ns(vec2(p.x*1.6+t*.02,t*.03))*.26+ns(vec2(p.x*4.-t*.03,3.+t*.02))*.07;
  float y=p.y-.1-w; float ray=.45+.55*ns(vec2(p.x*22.+ns(vec2(p.x*5.,t*.05))*6.,t*.12));
  float b=smoothstep(-.025,.03,y)*exp(-max(y,0.)*7.5)*ray*smoothstep(.12,.5,ns(vec2(p.x*1.3-t*.015,9.)));
  return b*mix(vec3(.03,.36,.22),vec3(.2,.08,.36),smoothstep(.0,.26,y)); }
vec3 stars(vec2 p){ vec2 g=p*vec2(150.,150.),c=floor(g); float r=h1(c); if(r<.986) return vec3(0); vec2 q=abs(fract(g)-.5-(vec2(h1(c+7.),h1(c+3.))-.5)*.5); float s=step(max(q.x,q.y),.08+.09*h1(c+1.)); return s*vec3(.75,.85,1.)*(.25+.75*h1(c+5.))*(.65+.35*sin(t*(.6+r*40.-39.)+r*900.)); }
vec3 soft(sampler2D q,vec2 v){ vec3 a=dec(textureLod(q,v,4.6).rgb)*1.5; for(int i=0;i<6;i++){ float k=float(i)*1.0472+.3; a+=dec(textureLod(q,v+vec2(cos(k),sin(k)*1.78)*.0075,4.6).rgb); } return a/7.5; }
void main(){
  vec2 px=gl_FragCoord.xy, s=vec2(px.x,res.y-px.y)/res; float A=res.x/res.y, B=16./9.;
  // стёкла: форма, преломление у края
  float gm=0.; vec2 pt=s*css, bend=vec2(0); for(int i=0;i<NGL;i++){ vec4 r=gr[i]; if(gp[i].y<=0.||pt.x<r.x||pt.y<r.y||pt.x>r.x+r.z||pt.y>r.y+r.w) continue; vec2 h=r.zw*.5,c=pt-r.xy-h,q=abs(c)-h+gp[i].x; float d=length(max(q,0.))+min(max(q.x,q.y),0.)-gp[i].x; if(d<0.){ gm=max(gm,gp[i].y*smoothstep(0.,-1.,d)); vec2 n=q.x>0.&&q.y>0.?normalize(q):q.x>q.y?vec2(1,0):vec2(0,1); bend=-n*sign(c)*exp(d/7.)*16.*gp[i].y; } }
  s+=bend/css;
  vec2 u=A>B?vec2(s.x,1.-(1.-s.y)*B/A):vec2(.56+(s.x-.5)*A/B,s.y);
  u=(u-vec2(.5,1.))*.975+vec2(.5,.99); u.x=clamp(u.x,0.,1.);
  float d=texture(depth,u).r; u+=(eye+vec2(sin(t*.13)*.35,cos(t*.1)*.2))*vec2(.0075,.004)*(d-.14);
  vec3 a=texture(depth,u).rgb; if(gm>0.){ vec3 b=vec3(0); for(int i=0;i<4;i++) b+=textureLod(depth,u+vec2(i<2?-.004:.004,(i&1)==0?-.007:.007),4.2).rgb; a=mix(a,b*.25,gm); } bool full=gm>.98; float sky=smoothstep(.2,.8,a.g), wa=smoothstep(.35,.8,a.b); vec2 v=u;
  const float Y0=.688; // линия берега
  if(wa>0.){ float k=clamp((u.y-Y0)/(1.-Y0),0.,1.); float f=mix(210.,46.,sqrt(k)); float n=ns(vec2(u.x*mix(60.,16.,k)+t*.25,u.y*f-t*1.1))-.5, m=ns(vec2(u.x*9.-t*.1,u.y*f*.45+t*.5))-.5; vec2 q=u+vec2(n*.6+m*.5,n*.5)*mix(.0015,.011,k); if(texture(depth,q).b>.5) v=q; }
  vec3 M,W,X; if(full){ M=soft(moon,v); W=soft(warm,v); X=soft(xmas,v); } else { M=dec(texture(moon,v).rgb); W=dec(texture(warm,v).rgb); X=dec(texture(xmas,v).rgb); if(gm>0.){ M=mix(M,soft(moon,v),gm); W=mix(W,soft(warm,v),gm); X=mix(X,soft(xmas,v),gm); } }
  X*=lights; W*=.9+.26*ns(vec2(v.x*22.,t*.9))*ns(vec2(v.x*9.+4.,t*2.3)+v.y*4.);
  vec3 ph=vec3(sin(t*.9),sin(t*.9+2.1),sin(t*.9+4.2)); X*=.75+.45*ph+.25*(ns(vec2(v.x*90.,v.y*90.+t*1.5))-.5);
  vec3 g=vec3(0); if(!full) for(int i=0;i<6;i++){ float q=float(i)*1.0472; vec2 e=vec2(cos(q),sin(q)*1.78); g+=dec(textureLod(warm,v+e*.006,3.).rgb)*.6+dec(textureLod(warm,v+e*.02,5.).rgb)+dec(textureLod(xmas,v+e*.008,4.).rgb)*.7*lights; }
  vec3 c=M*.6+W*.9+X+g*.045*(1.-.5*sky);
  vec2 sp=vec2(u.x*1.78,.62-u.y); if(sky>0.) c+=sky*(aurora(sp)*north+stars(sp)*(1.-gm)*smoothstep(-.1,.25,sp.y)*.9);
  if(wa>0.){ vec2 r=vec2(v.x*1.78,(v.y-Y0)*1.05+.02); c+=wa*aurora(r)*north*.4*smoothstep(.02,.16,r.y); }
  // дым из труб, кубиками
  for(int i=0;i<CHN;i++){ vec3 C=chim[i]; vec2 q=(v-C.xy)*vec2(1.78,-1.); if(full||wa>.5||q.y<-.01||q.y>.32||abs(q.x)>.16) continue; float z=1.27/C.z; // один блок на этом расстоянии
    for(int j=0;j<7;j++){ float id=float(j)+float(i)*9., l=fract(t*.075+float(j)/7.+h1(vec2(id,2.))*.05); vec2 e=q-vec2(l*l*7.+sin(l*7.+id)*.7,l*20.)*z; float r=(.45+1.15*l)*z; float k=step(max(abs(e.x),abs(e.y)),r); c=mix(c,vec3(.17,.2,.27),k*.42*(1.-gm)*(1.-l)*smoothstep(0.,.08,l)); } }
  c=c*(2.51*c+.03)/(c*(2.43*c+.59)+.14); c=pow(clamp(c,0.,1.),vec3(1./2.2)); c=mix(c,vec3(dot(c,vec3(.3,.59,.11))),max(mono,gm*.86));
  // снег
  vec2 q=s*vec2(A,1.); if(!full) for(int i=0;i<5;i++){ float f=float(i),z=mix(24.,7.,f/4.); vec2 g2=q*z; g2.y-=t*(.55+.13*f)*mix(1.25,.9,f/4.); g2.x+=sin(t*.3+f*2.)*.4+t*.12; vec2 id=floor(g2); float r=h1(id+f*17.); if(r>snow*.34) continue; vec2 e=abs(fract(g2)-.5-(vec2(h1(id+3.),h1(id+9.))-.5)*.7); float w=mix(.035,.05,h1(id+5.)); c=mix(c,vec3(.86,.92,1.),(1.-smoothstep(w*.8,w,max(e.x,e.y)))*mix(.35,.75,f/4.)*(1.-gm)); }
  c*=mix(1.,.5,dim)*(1.-.45*smoothstep(.7,.95,s.y)); c+=(h1(px+fract(t))-.5)/255.; o=vec4(c,1.);
}`;

// своя картинка: то же стекло и тот же снег поверх неё
const FP = `#version 300 es
precision highp float;
uniform sampler2D pic; uniform vec2 res, eye, ps, css; uniform float t, snow, dim, mono; uniform vec4 gr[NGL]; uniform vec2 gp[NGL]; out vec4 o;
float h1(vec2 p){ vec3 q=fract((p.xyx+.317)*.1031); q+=dot(q,q.yzx+33.33); return fract((q.x+q.y)*q.z); }
float ns(vec2 p){ vec2 i=floor(p),f=fract(p); f=f*f*(3.-2.*f); return mix(mix(h1(i),h1(i+vec2(1,0)),f.x),mix(h1(i+vec2(0,1)),h1(i+1.),f.x),f.y); }
void main(){
  vec2 px=gl_FragCoord.xy, s=vec2(px.x,res.y-px.y)/res; float A=res.x/res.y, P=ps.x/ps.y;
  float gm=0.; vec2 pt=s*css, bend=vec2(0); for(int i=0;i<NGL;i++){ vec4 r=gr[i]; if(gp[i].y<=0.||pt.x<r.x||pt.y<r.y||pt.x>r.x+r.z||pt.y>r.y+r.w) continue; vec2 h=r.zw*.5,c=pt-r.xy-h,q=abs(c)-h+gp[i].x; float d=length(max(q,0.))+min(max(q.x,q.y),0.)-gp[i].x; if(d<0.){ gm=max(gm,gp[i].y*smoothstep(0.,-1.,d)); vec2 n=q.x>0.&&q.y>0.?normalize(q):q.x>q.y?vec2(1,0):vec2(0,1); bend=-n*sign(c)*exp(d/7.)*16.*gp[i].y; } }
  s+=bend/css; vec2 u=A>P?vec2(s.x,(s.y-.5)*P/A+.5):vec2((s.x-.5)*A/P+.5,s.y); u=(u-.5)*.98+.5+eye*vec2(.006,.004);
  vec3 c=texture(pic,u).rgb; if(gm>0.){ float l=log2(max(ps.x,ps.y)/150.); vec3 b=textureLod(pic,u,l).rgb*1.5; for(int i=0;i<6;i++){ float k=float(i)*1.0472+.3; b+=textureLod(pic,u+vec2(cos(k),sin(k)*P)*.008,l).rgb; } c=mix(c,b/7.5,gm); }
  c*=mix(.8,.55,gm)*(1.-.4*smoothstep(.2,0.,s.y))*(1.-.25*smoothstep(.5,0.,s.x)); // светлая картинка не должна съедать надписи
  c=mix(c,vec3(dot(c,vec3(.3,.59,.11))),max(mono,gm*.86)); bool full=gm>.98;
  vec2 q=s*vec2(A,1.); if(!full) for(int i=0;i<5;i++){ float f=float(i),z=mix(24.,7.,f/4.); vec2 g2=q*z; g2.y-=t*(.55+.13*f)*mix(1.25,.9,f/4.); g2.x+=sin(t*.3+f*2.)*.4+t*.12; vec2 id=floor(g2); float r=h1(id+f*17.); if(r>snow*.34) continue; vec2 e=abs(fract(g2)-.5-(vec2(h1(id+3.),h1(id+9.))-.5)*.7); float w=mix(.035,.05,h1(id+5.)); c=mix(c,vec3(.86,.92,1.),(1.-smoothstep(w*.8,w,max(e.x,e.y)))*mix(.35,.75,f/4.)*(1.-gm)); }
  c*=mix(1.,.5,dim)*(1.-.35*smoothstep(.7,.95,s.y)); o=vec4(c,1.);
}`;
const NG = 16;
export async function scene(cv, src, chim, opt) {
  const gl = cv.getContext('webgl2', { antialias: false, alpha: false, powerPreference: 'low-power' }); if (!gl) return null;
  const sh = (k, s) => { const x = gl.createShader(k); gl.shaderSource(x, s); gl.compileShader(x); if (!gl.getShaderParameter(x, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(x)); return x; };
  const make = f => { const p = gl.createProgram(); gl.attachShader(p, sh(gl.VERTEX_SHADER, '#version 300 es\nvoid main(){ vec2 p=vec2((gl_VertexID<<1)&2,gl_VertexID&2); gl_Position=vec4(p*2.-1.,0,1); }')); gl.attachShader(p, sh(gl.FRAGMENT_SHADER, f.replaceAll('CHN', chim.length).replaceAll('NGL', NG))); gl.linkProgram(p); if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(p)); gl.useProgram(p); return p; }; const p = make(FS);
  const U = n => gl.getUniformLocation(p, n), names = ['moon', 'warm', 'xmas', 'depth'];
  const im = await Promise.all(names.map(async n => { const i = new Image(); i.src = src[n]; await i.decode(); return i; }));
  im.forEach((i, k) => { gl.activeTexture(gl.TEXTURE0 + k); gl.bindTexture(gl.TEXTURE_2D, gl.createTexture()); gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, i); gl.generateMipmap(gl.TEXTURE_2D); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE); gl.uniform1i(U(names[k]), k); });
  gl.uniform3fv(U('chim'), chim.flat()); const all = p => Object.fromEntries(['res', 'eye', 't', 'snow', 'dim', 'mono', 'css', 'gr', 'gp', 'lights', 'north', 'ps', 'pic'].map(n => [n, gl.getUniformLocation(p, n)])), u1 = all(p); let u = u1, p2 = null, u2 = null, tex = null, ps = [1, 1], shown = '';
  // картинку грузим, когда её выбрали; большую уменьшаем под видеокарту
  const load = async n => { shown = n; if (!n) { dirty = true; return; } try { const i = new Image(); i.src = 'bg/' + n; await i.decode(); if (shown !== n) return; const k = Math.min(1, 3840 / Math.max(i.naturalWidth, i.naturalHeight)), c = document.createElement('canvas'); c.width = Math.max(1, Math.round(i.naturalWidth * k)); c.height = Math.max(1, Math.round(i.naturalHeight * k)); const x = c.getContext('2d'); x.imageSmoothingQuality = 'high'; x.drawImage(i, 0, 0, c.width, c.height); if (!p2) { p2 = make(FP); u2 = all(p2); gl.uniform1i(u2.pic, 4); } gl.activeTexture(gl.TEXTURE4); if (tex) gl.deleteTexture(tex); tex = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, tex); gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, c); gl.generateMipmap(gl.TEXTURE_2D); for (const [a, b] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR], [gl.TEXTURE_WRAP_S, gl.MIRRORED_REPEAT], [gl.TEXTURE_WRAP_T, gl.MIRRORED_REPEAT]]) gl.texParameteri(gl.TEXTURE_2D, a, b); ps = [c.width, c.height]; dirty = true; } catch (e) { console.warn('картинка фона не открылась', e); } }; const gr = new Float32Array(NG * 4), gp = new Float32Array(NG * 2); let sig = '', mono = 0;
  let T = opt.start || 20, last = 0, ex = 0, ey = 0, mx = 0, my = 0, dim = 0, snow = opt.snow ? 1 : 0, scale = Math.min(1.5, devicePixelRatio || 1), acc = 0, n = 0, dirty = true;
  addEventListener('pointermove', e => { mx = e.clientX / innerWidth * 2 - 1; my = e.clientY / innerHeight * 2 - 1; });
  addEventListener('resize', () => dirty = true);
  const frame = now => {
    requestAnimationFrame(frame); if ((opt.pic || '') !== shown) load(opt.pic || ''); if (document.hidden) { last = now; return; }
    const gap = now - last; if (opt.fps < 60 && gap < 1000 / opt.fps - 3) return; const dt = Math.min(.1, gap / 1000); last = now;
    let g = 0, q = ''; gp.fill(0); for (const e of opt.glass()) { if (g === NG) break; const r = e.getBoundingClientRect(), a = +(e.closest('.view') ? getComputedStyle(e.closest('.view')).opacity : 1); if (!r.width || a < .02 || r.right < 0 || r.left > innerWidth) continue; gr.set([r.left, r.top, r.width, r.height], g * 4); gp.set([parseFloat(getComputedStyle(e).borderTopLeftRadius) || 0, a], g * 2); q += r.left.toFixed(1) + r.top.toFixed(1) + r.width + r.height + a; g++; }
    if (q !== sig) { sig = q; dirty = true; } const wantDim = opt.dim ? 1 : 0, still = !opt.motion && Math.abs(dim - wantDim) < .004 && !dirty; if (still) return;
    if (opt.motion) { T += dt; // слабая видеокарта: уменьшаем разрешение фона, а не плавность
      if (gap < 200) { acc += gap; if (++n === 90) { if (acc / n > 1000 / opt.fps * 1.35 && scale > .55) { scale *= .8; dirty = true; } acc = n = 0; } } }
    const k = 1 - Math.exp(-dt * 2.2); ex += (mx - ex) * k; ey += (my - ey) * k; dim += (wantDim - dim) * (1 - Math.exp(-dt * 7)); mono += ((opt.mono ? 1 : 0) - mono) * (opt.motion ? 1 - Math.exp(-dt * 5) : 1); snow += ((opt.snow ? 1 : 0) - snow) * (1 - Math.exp(-dt * 1.5));
    const w = Math.round(innerWidth * scale), h = Math.round(innerHeight * scale); if (cv.width !== w || cv.height !== h) { cv.width = w; cv.height = h; gl.viewport(0, 0, w, h); } dirty = false;
    const own = opt.pic && tex; gl.useProgram(own ? p2 : p); u = own ? u2 : u1; if (own) gl.uniform2f(u.ps, ...ps); else { gl.uniform1f(u.lights, opt.lights ? 1 : 0); gl.uniform1f(u.north, opt.north ? 1 : 0); }
    gl.uniform2f(u.res, w, h); gl.uniform2f(u.eye, opt.motion ? ex : 0, opt.motion ? ey : 0); gl.uniform1f(u.t, T); gl.uniform1f(u.snow, opt.motion ? snow : opt.snow ? 1 : 0); gl.uniform1f(u.dim, dim); gl.uniform1f(u.mono, mono); gl.uniform2f(u.css, innerWidth, innerHeight); gl.uniform4fv(u.gr, gr); gl.uniform2fv(u.gp, gp); gl.drawArrays(gl.TRIANGLES, 0, 3);
  };
  requestAnimationFrame(frame); return { redraw: () => dirty = true, get scale() { return scale; } };
}
