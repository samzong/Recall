const repeat=(count,build)=>Array.from({length:count},(_,i)=>build(i,i/(count-1))).join('')
const stroke=(d,color,width=1,opacity=1)=>`<path d="${d}" fill="none" stroke="${color}" stroke-width="${width}" opacity="${opacity}"/>`
const disc=(x,y,r,fill)=>`<circle cx="${x}" cy="${y}" r="${r}" fill="${fill}"/>`
const gradient=(id,a,b)=>`<linearGradient id="${id}" x2="0" y2="1"><stop stop-color="${a}"/><stop offset="1" stop-color="${b}"/></linearGradient>`
const round=x=>Math.round(x*10)/10

function handoff(id){
 const waves=repeat(54,(_,v)=>`M-60 ${round(26+v*180)}C167 ${round(26+v*235)} 190 ${round(480-v*160)} 424 ${round(288-v*110)}S715 ${round(-54+v*219)} 854 ${round(35+v*120)}`)
 const ridge=repeat(75,(_,v)=>`M-60 ${round(460-v*136)}C212 ${round(475-v*136)} 309 ${round(36+v*169)} 489 ${round(232+v*100)}S707 ${round(495-v*221)} 874 ${round(321-v*150)}`)
 return `<defs>${gradient(id+'sky','#132aac','#497dff')}${gradient(id+'star','#fff8bf','#ff794b')}</defs>
 <rect width="800" height="440" fill="url(#${id}sky)"/>
 ${disc(515,187,124,`url(#${id}star)`)}
 <g class="drift">${stroke(waves,'#bbfaff',1.5,.91)}</g>
 <path d="M-60 324C212 339 309 205 489 332S707 274 874 171V500H-60Z" fill="#101c7e"/>
 <g class="counter">${stroke(ridge,'#0b195e',2.25)}${stroke(ridge,'#9ad3ff',.85)}</g>
 ${disc(244,254,17,'#ff743a')}
 ${stroke('M106 112h27m-13.5-13.5v27M674 319h20m-10-10v20','#f0fbff',2)}`
}
function retract(id){
 const cut=repeat(55,(_,v)=>`M${round(100+v*329)} 489L${round(442+v*326)} -42`)
 return `<rect width="800" height="440" fill="#ff6539"/>
 <defs><clipPath id="${id}mask">${disc(422,227,182,'white')}</clipPath></defs>
 ${disc(422,227,182,'#ffeab9')}
 <g clip-path="url(#${id}mask)">${stroke(cut,'#ff7543',2)}</g>
 <g class="counter">${repeat(23,i=>`<path d="M0 0l156-134v76h140V58H156v76Z" transform="translate(${114+i*11} ${273-i*5})" fill="${i===22?'#251936':'#ff7146'}" stroke="#251936" stroke-width="2.5"/>`)}</g>`
}
function changes(){
 const pane=repeat(26,(i,v)=>`<g transform="translate(${i*13-164} ${round(43*Math.cos(v*6.28))})"><path d="M284 121l180-95 55 314-180 97Z" fill="#004e46" stroke="#9fffe0" stroke-width="2"/></g>`)
 return `<rect width="800" height="440" fill="#006950"/>${disc(399,223,300,'#18a67d')}
 <g class="drift">${pane}${stroke(repeat(18,i=>`M${468+3*i} ${153+16*i}l153-80`),'#50e6b9',1.6)}</g>
 ${stroke('M0 305Q151 46 315 225T623 224Q735 125 817 211','#e9ff62',6)}
 ${disc(604,244,19,'#e9ff62')}`
}
function icons(){
 const pixels=['1111111111111','1000000000001','1011000000001','1001100000001','1000110000001','1001100000001','1011001111101','1000000000001','1111111111111']
 const figure=pixels.map((line,y)=>[...line].map((v,x)=>v==='1'?`M${x*25} ${y*25}h24v24h-24Z`:'').join('')).join('')
 return `<rect width="800" height="440" fill="#f5d753"/>
 ${stroke(repeat(38,i=>`M${i*25-60} 0v440M0 ${i*25-110}h800`),'#995534',.75,.55)}
 <g class="counter">${repeat(12,i=>`<path fill="${i===11?'#221d3d':i<6?'#ff5826':'#f6e889'}" d="${figure}" transform="translate(${156+11*i} ${145-7*i})" stroke="#181435" stroke-width="2"/>`)}</g>`
}
function forget(id){
 const rings=repeat(48,i=>`<ellipse cx="400" cy="${288-i*2.7}" rx="${299-i*4.3}" ry="${130-i*1.5}"/>`)
 return `<rect width="800" height="440" fill="#cebffa"/>
 <g stroke="#1f1a6e" stroke-width="2.5" fill="none" transform="rotate(-19 400 220)">${rings}</g>
 <defs>${gradient(id+'disk','#ffedf3','#ed614b')}</defs>
 <g class="drift">${disc(410,184,106,`url(#${id}disk)`)}</g>
 <g stroke="#271c92" fill="none" stroke-width="2" transform="rotate(-19 400 220)">${repeat(32,i=>`<path d="M${101+i*4.3} ${288-i*2.7}a${299-i*4.3} ${130-i*1.5} 0 0 0 ${598-i*8.6} 0"/>`)}</g>`
}
function tokens(){
 const fan=repeat(57,i=>`<rect x="259" y="58" rx="109" width="285" height="325" transform="rotate(${i*3.12} 490 228)"/>`)
 return `<rect width="800" height="440" fill="#ffbcce"/>
 <g class="drift"><g fill="none" stroke="#a1204a" stroke-width="2" transform="translate(-142 -6)">${fan}</g></g>
 <g fill="none" stroke="#1a2abc" stroke-width="2" transform="translate(933 446) rotate(180)">${fan}</g>
 ${disc(400,220,48,'#fc5927')}`
}
const drawings={handoff,retract,icons,changes,forget,tokens}
function cover(slug){
 const id='ink-'+slug
 return `<div class="print-cover"><svg viewBox="0 0 800 440" preserveAspectRatio="xMidYMid slice" aria-hidden="true" focusable="false">
 ${(drawings[slug]||handoff)(id)}
 <filter id="${id}grain" x="0" y="0" width="100%" height="100%"><feTurbulence type="fractalNoise" baseFrequency=".57" numOctaves="3" stitchTiles="stitch"/></filter>
 <rect width="800" height="440" filter="url(#${id}grain)" opacity=".22" style="mix-blend-mode:overlay"/>
 </svg></div>`
}
export {cover}
