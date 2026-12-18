const cols=132,rows=30
const width=cols*6,height=rows*10
const noise=(x,y)=>{
 const n=Math.sin(x*21.73+y*4.617)*4127
 return n-Math.floor(n)
}

function horizon(plot){
 const {sin,cos,hypot}=Math
 for(let x=0;x<width;x+=6){
   const terrain=(u,phase)=>cos(u/78+phase)*32+sin(u/37+phase)*14+sin(u/15)*4+sin(u*.22)*2
   const far=160+terrain(x,1.5)-Math.abs(x-400)*.1
   const mid=205+terrain(x+75,2)+sin(x*.026)*8-Math.abs(x-400)*.115
   const near=255+terrain(x-190,4)-Math.abs(x-415)*.16
   for(let y=0;y<height;y+=10){
     const n=noise(x,y)
     const r=hypot(x-506,y-108)
     if(r<90)plot(x,y,y>90&&y%30===0?' ':y<65?'#':y<110?'=':'-',y<70?'sun':'gold')
     if(y>far)plot(x,y,y-far<10?'+':n>.64?':':'.','distant')
     if(y>mid)plot(x,y,y-mid<10?'*':y-mid<28?'=':n>.59?'+':':','ridge')
     if(y>near){
       const line=y-near
       const ch=line<10?'#':line<22?'*':line<39?'+':line<62?':':n>.72?'.':' '
       plot(x,y,ch,line<22?'foam':line<45?'teal':'distant')
     }
   }
 }
}

function rings(plot){
 const {sin,cos}=Math
 const depths=new Map()
 for(const side of [-1,1]){
   const a=side*.86,b=-side*.37
   for(let u=0;u<6.284;u+=.017){
     for(let v=0;v<6.284;v+=.083){
       const d=116+32*cos(v)
       const x=d*cos(u),y=d*sin(u)*cos(a)-32*sin(v)*sin(a)
       const z=d*sin(u)*sin(a)+32*sin(v)*cos(a)
       const col=Math.round((width/2+side*92+x*cos(b)-y*sin(b))/6)
       const row=Math.round((height/2+x*sin(b)+y*cos(b))/10)
       const cell=row*cols+col
       if(z<depths.get(cell))continue
       depths.set(cell,z)
       const light=.54-.18*cos(u)*cos(v)-.38*sin(u)*cos(v)+.18*sin(v)
       const shade=Math.max(0,Math.min(7,Math.floor(light*8)))
       const color=side===1?['distant','ridge','iris']:['shadow','teal','foam']
       plot(col*6,row*10,'.:-=+*#@'[shade],color[Math.floor(shade/3)])
     }
   }
 }
}

function blocks(plot){
 const cube=(cx,cy,size,hot)=>{
   for(let x=0;x<width;x+=6){
     const dx=Math.abs(x-cx)
     if(dx>size)continue
     for(let y=0;y<height;y+=10){
       const dy=y-cy
       if(dy<dx/2-size/2||dy>size*1.38-dx/2)continue
       const top=dy<size/2-dx/2
       const edge=top?dy-dx/2+size/2<9:dx<5||dy-size/2+dx/2<9
       const side=top?0:x<cx?1:2
       const ink=hot?['sun','gold','copper']:['foam','teal','ridge']
       plot(x,y,edge?'#':['+','=',':'][side],ink[side])
     }
   }
 }
 cube(234,116,73,false)
 cube(558,116,73,false)
 cube(396,190,72,false)
 cube(396,49,64,true)
}
function consoleArt(plot){
 const cell=(x,y,ch,ink)=>plot(x*6,y*10,ch,ink)
 for(let layer=2;layer>=0;layer--){
   const left=25+9*layer,top=6-2*layer
   for(let i=0;i<=64;i++){
     for(let j=0;j<=21;j++){
       const edge=i===0||i===64||j===0||j===21
       const ink=['teal','ridge','distant'][layer]
       if(edge)cell(left+i,top+j,i===0||i===64?'|':'=',ink)
       else cell(left+i,top+j,layer&&j%2===0?'.':' ','distant')
     }
   }
 }
 for(let j=0;j<=12;j++){
   for(let n=0;n<6;n++)cell(41+Math.round(1.9*(6-Math.abs(6-j)))+n,11+j,n<2?'+':'#',n<2?'teal':'foam')
 }
 for(let i=0;i<16;i++){
   cell(61+i,22,'=','gold')
   cell(61+i,23,'#','sun')
 }
}
function chart(plot){
 for(let i=0;i<9;i++){
   const h=[4,9,7,15,11,19,13,17,24][i]
   for(let j=0;j<h;j++){
     for(let k=0;k<7;k++){
       const color=i===8?'gold':j>10?'teal':'ridge'
       plot((22+i*10+k)*6,(26-j)*10,j===h-1?'#':j>5?'=':'+',color)
     }
   }
 }
}
function forget(plot){
 for(let x=0;x<width;x+=6){
   for(let y=0;y<height;y+=10){
     const u=x-width/2,v=y-height/2
     const r=Math.hypot(u,v)
     const orbit=Math.hypot(u-.22*v,(v+.22*u)*3.15)
     if(r<100){
       const light=(u*.3+v*.7+95)/190
       plot(x,y,'@#%*+-:.'[Math.min(7,Math.floor(light*8))],light<.42?'foam':light<.68?'teal':'ridge')
     }
     if(orbit>127&&orbit<328&&(r>=100||v+.22*u>0)){
       const band=Math.floor((orbit-127)/8)%5
       if(band<4)plot(x,y,'#=-.'[band],orbit<147?'gold':band===0?'iris':'ridge')
     }
   }
 }
}
const drawings={handoff:horizon,tokens:rings,changes:blocks,terminal:consoleArt,usage:chart,forget}
const prints=new Map()
function artwork(slug){
 const grid=Array.from({length:rows},()=>Array(cols))
 const plot=(x,y,char,ink)=>{
   if(x>=0&&x<width&&y>=0&&y<height)grid[y/10][x/6]=[char,ink]
 }
 for(let y=0;y<height;y+=10){
   for(let x=0;x<width;x+=6){
     const n=noise(x,y)
     if(n>.965)plot(x,y,n>.994?'+':'.',n>.994?'star':'distant')
   }
 }
 const draw=drawings[slug]||horizon
 draw(plot)
 return grid.map((row,i)=>{
   const chunks=[]
   for(let j=0;j<cols;j++){
     const [char,ink]=row[j]||[]
     if(!ink||char===' ')continue
     const last=chunks.at(-1)
     if(last&&last.ink===ink&&last.x+last.s.length===j)last.s+=char
     else chunks.push({x:j,ink,s:char})
   }
   return '<text y="'+(i*10+9)+'">'+chunks.map(c=>`<tspan x="${c.x*6}" class="${c.ink}">${c.s}</tspan>`).join('')+'</text>'
 }).join('')
}
export function cover(slug){
 if(!prints.has(slug))prints.set(slug,artwork(slug))
 return `<div class="ascii-art" aria-hidden="true"><svg viewBox="0 0 ${width} ${height}" focusable="false">${prints.get(slug)}</svg></div>`
}
