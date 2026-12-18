const vertex = `#version 300 es
precision highp float;
uniform float time, theme, size, pulse;
uniform vec2 tilt;
in vec2 destination;
uniform float morph;
out vec4 color;
const float tau=6.2831853;
float hash(uint k){
 k=(k^(k>>16u))*0x7feb352du;
 k=(k^(k>>15u))*0x846ca68bu;
 return float(k^(k>>16u))/4294967295.;
}
void main(){
 uint id=uint(gl_VertexID);
 float ra=hash(id*5u),rb=hash(id*5u+1u),rc=hash(id*5u+2u),rd=hash(id*5u+3u);
 float t=ra;
 float v=t*tau;
 float u=rb*tau+time*(.34+.13*cos(v));
 float s=sin(time*.9);
 float z=t+.067*sin(3.*v+.95*s);
 float noise=(rc-.5)*pow(rd,5.)*(.23+.57*pow(1.-t,3.));
 float ph=.82*sin(time*.75)+.23*cos(time*1.72);
 float radius=.638+.046*cos(v+time)+.032*sin(3.*u+v+ph);
 float x=cos(u)*(.39+.11*t)+.8*(z-.5)+.08*cos(u+v+ph)+noise;
 float y=sin(u)*radius+.1*cos(u-v*.5-ph)+.039*sin(3.*u+v+ph)+noise;
 float depth=cos(u)*.52-(t-.5)*.75;
 vec2 p=vec2(x,y);
 p+=tilt*depth*vec2(.24,.22);
 float wave=sin(3.*u-2.*v-time*1.4);
 p*=1.+.039*wave+.05*s+.24*pulse*sin(u*2.+time);
 float a=-.76+.16*sin(time*.61)+tilt.x*.36+.88*pulse;
 p=mat2(cos(a),sin(a),-sin(a),cos(a))*p;
 float light=pow(max(0.,cos(v-time*1.75)),10.);
 vec2 point=destination;
 float halo=pow(rd,13.)*.115;
 point+=vec2(cos(u),sin(u))*(halo+.006);
 point+=vec2(sin(time*1.2+v+point.y),cos(time*1.35+v+point.x))*.004;
 point+=tilt*.025;
 float gather=smoothstep(ra*.18,.78+ra*.22,morph);
 p=mix(p,point,gather)+sin(gather*3.1415926)*vec2(.21*cos(u*3.+v),.19*sin(u-v));
 gl_Position=vec4(p.x*.91,-p.y,0.,1.);
 float f=.48+.27*sin(u+v+ph)+.19*sin(2.*u)+.27*cos(u);
 vec3 cold=mix(vec3(.16,.29,.72),vec3(.02,.40,.59),smoothstep(.08,.56,f));
 cold=mix(cold,vec3(.02,.57,.51),smoothstep(.55,1.,f));
 vec3 hot=mix(vec3(.23,.35,.74),vec3(.25,.93,.82),smoothstep(.1,.9,f));
 float alpha=(.29+.15*cos(v*3.+.65*s)+.17*light+.12*rd);
 alpha*=1.-smoothstep(.91,1.,max(abs(p.x*.91),abs(p.y)));
 vec3 tint=mix(cold,hot,theme)+light*.14;
 float run=smoothstep(-.66,.7,point.x*.6+point.y*.55+.28*sin(time*1.2));
 vec3 ink=mix(vec3(.26,.32,.84),vec3(.11,.88,.80),run);
 tint=mix(tint,mix(ink,tint,.23),gather);
 alpha*=mix(1.,mix(.88,.48,theme),gather);
 color=vec4(tint,alpha*mix(1.22,1.04,theme));
 gl_PointSize=max(1.,size*(.48+.95*rc+.25*light+.15*depth));
}`
const fragment=`#version 300 es
precision mediump float;
in vec4 color;
out vec4 pixel;
void main(){
 float fade=1.-smoothstep(.38,.5,max(abs(gl_PointCoord.x-.5),abs(gl_PointCoord.y-.5)));
 pixel=vec4(color.rgb,color.a*fade);
}`
function samples(image){
 const tile=document.createElement('canvas')
 tile.width=tile.height=256
 const ctx=tile.getContext('2d',{willReadFrequently:true})
 ctx.drawImage(image,0,0,256,256)
 const rgba=ctx.getImageData(0,0,256,256).data
 const pixels=[]
 for(let i=0;i<65536;i++)if(rgba[i*4+3]>100)pixels.push(i)
 if(!pixels.length)return null
 const points=new Float32Array(149000*2)
 let seed=71
 for(let i=0;i<points.length;i+=2){
   seed=Math.imul(1664525,seed)+1013904223>>>0
   const n=pixels[seed%pixels.length]
   points[i]=((n%256)+(seed&255)/256-128)*1.54/256
   points[i+1]=((n>>8)+((seed>>8)&255)/256-128)*1.54/256
 }
 return points
}
export function ring(host,initialPlay) {
 const surface=host.querySelector('canvas')
 const gl=surface.getContext('webgl2',{alpha:true,antialias:false,powerPreference:'low-power'})
 let count=0, loc={}
 if(gl){
   const program=gl.createProgram()
   for(const [type,text] of [[gl.VERTEX_SHADER,vertex],[gl.FRAGMENT_SHADER,fragment]]){
     const shader=gl.createShader(type)
     gl.shaderSource(shader,text)
     gl.compileShader(shader)
     if(!gl.getShaderParameter(shader,gl.COMPILE_STATUS))throw Error(gl.getShaderInfoLog(shader))
     gl.attachShader(program,shader)
   }
   gl.linkProgram(program)
   if(!gl.getProgramParameter(program,gl.LINK_STATUS))throw Error(gl.getProgramInfoLog(program))
   gl.useProgram(program)
   for(const name of ['time','theme','size','pulse','tilt','morph'])loc[name]=gl.getUniformLocation(program,name)
   const shape=gl.getAttribLocation(program,'destination')
   gl.bindBuffer(gl.ARRAY_BUFFER,gl.createBuffer())
   gl.bufferData(gl.ARRAY_BUFFER,149000*8,gl.DYNAMIC_DRAW)
   gl.enableVertexAttribArray(shape)
   gl.vertexAttribPointer(shape,2,gl.FLOAT,false,0,0)
   gl.enable(gl.BLEND)
 }
 const ctx=gl?null:surface.getContext('2d')
 if(!gl&&!ctx)return
 let clock=0,last=0,frame=0,x=0,y=0,targetX=0,targetY=0,burst=0
 let playing=initialPlay,dark=false,drag=null,visible=false
 let shape=null, queued=null, mix=0, shapeTime=0
 function loadShape(){
   shape=queued
   if(gl&&shape)gl.bufferSubData(gl.ARRAY_BUFFER,0,shape)
 }
 const fallback=()=>{
   ctx.clearRect(0,0,surface.width,surface.height)
   const w=surface.width*.5,h=surface.height*.5
   const a=-.76+.17*Math.sin(clock*.61)+x*.36+burst
   ctx.save()
   ctx.translate(w,h)
   ctx.scale(w*.91,h)
   ctx.rotate(a)
   ctx.globalAlpha=.58
   for(let i=0;i<120;i++){
     const v=i/120*Math.PI*2,t=i/120
     ctx.fillStyle='hsl('+(221+23*Math.sin(v+clock*.91))+' 65% '+(dark?73:46)+'%)'
     for(let j=0;j<260;j++){
       const u=(j/260)*Math.PI*2+clock*.46+v*.5
       const wind=Math.sin(j*283.1+i*72.17)*.018
       const z=Math.cos(u)*.52-(t-.5)*.75
       const px=Math.cos(u)*(.39+.11*t)+.8*(t+.068*Math.sin(v*3+Math.sin(clock))-.5)+.071*Math.cos(u+v+Math.sin(clock))+x*z*.24+wind
       const py=Math.sin(u)*(.62+.065*Math.cos(v+clock))+.11*Math.cos(u-v*.5)+.04*Math.sin(3*u+v+clock)+y*z*.22+wind
       let dx=px,dy=py
       if(shape&&mix){
         const k=(i*260+j)*2
         const tx=shape[k]*Math.cos(a)+shape[k+1]*Math.sin(a)
         const ty=shape[k+1]*Math.cos(a)-shape[k]*Math.sin(a)
         dx+=(tx-dx+wind)*mix
         dy+=(ty-dy+wind)*mix
       }
       ctx.fillRect(dx,dy,.0055,.0055)
     }
   }
   ctx.restore()
 }
 function paint(){
   if(!surface.width||!surface.height)return
   if(!gl){fallback();return}
   gl.viewport(0,0,surface.width,surface.height)
   gl.clear(gl.COLOR_BUFFER_BIT)
   gl.blendFuncSeparate(gl.SRC_ALPHA,dark?gl.ONE:gl.ONE_MINUS_SRC_ALPHA,gl.ONE,gl.ONE_MINUS_SRC_ALPHA)
   gl.uniform1f(loc.size,surface.width/446*Math.sqrt(149000/count))
   gl.uniform1f(loc.time,clock)
   gl.uniform1f(loc.morph,mix)
   gl.uniform1f(loc.theme,+dark)
   gl.uniform1f(loc.pulse,burst)
   gl.uniform2f(loc.tilt,x,y)
   gl.drawArrays(gl.POINTS,0,count)
 }
 function step(now){
   frame=0
   const dt=Math.min((now-last)*.001,.05)
   if(dt>=(gl?.021:.04)){
     last=now
     clock+=dt
     x+=(targetX-x)*(1-Math.exp(-dt*6))
     y+=(targetY-y)*(1-Math.exp(-dt*6))
     let delta=Math.max(0,now-shapeTime)/550
     shapeTime=now
     if(shape!==queued){
       const duration=mix*(queued?.44:1)
       if(delta>=duration){
         delta-=duration
         mix=0
         loadShape()
       }else{
         mix-=delta/(queued?.44:1)
         delta=0
       }
     }
     if(shape)mix=Math.min(1,mix+delta)
     burst*=Math.exp(-dt*2.65)
     paint()
   }
   if(visible&&playing&&!document.hidden)frame=requestAnimationFrame(step)
 }
 function start(){
   cancelAnimationFrame(frame)
   if(!visible)return
   const width=host.clientWidth
   const ratio=Math.min(devicePixelRatio,2,1550/Math.max(1,width))
   const side=Math.round(width*ratio)
   if(surface.width!==side){
     surface.width=side
     surface.height=Math.round(host.clientHeight*ratio)
   }
   count=Math.min(149000,Math.max(72000,Math.round(72000*(width/300)**2)))
   if(!playing){
     if(queued!==shape)loadShape()
     mix=shape?1:0
   }
   paint()
   if(playing&&!document.hidden)frame=requestAnimationFrame(step)
 }
 const observe=new ResizeObserver(start)
 observe.observe(host)
 document.addEventListener('visibilitychange',start)
 surface.onpointermove=e=>{
   const r=surface.getBoundingClientRect()
   targetX=(e.clientX-r.left)/r.width*2-1
   targetY=(e.clientY-r.top)/r.height*2-1
   if(drag!==null){
     clock+=(e.clientX-drag)*.018
     drag=e.clientX
     targetX*=1.65
   }
 }
 surface.onpointerdown=e=>{
   if(!playing)return
   surface.setPointerCapture(e.pointerId)
   drag=e.clientX
   burst=.82
 }
 surface.onpointerleave=()=>{targetX=targetY=0}
 surface.onpointerup=surface.onpointercancel=()=>{drag=null}
 surface.addEventListener('webglcontextlost',()=>{visible=false;cancelAnimationFrame(frame);host.classList.add('still')})
 return state=>{
   if(host.classList.contains('still'))return
   if('logo' in state){
     shapeTime=performance.now()
     queued=state.logo?samples(state.logo):null
     if(!mix)loadShape()
   }
   if(state.visible!==undefined)visible=state.visible
   if(state.dark!==undefined)dark=state.dark
   if(state.play!==undefined)playing=state.play
   start()
 }
}
