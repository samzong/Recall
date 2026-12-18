const series=(length,draw)=>Array.from({length},(_,i)=>draw(i)).join('')
function stamp(id,x,y,size){
 const src=id==='recall'?'./assets/recall.svg':'./assets/marks/'+id+'.svg'
 return `<g stroke="none" transform="translate(${x},${y})"><rect width="${size}" height="${size}" rx="${size/5}" fill="#f7fcff"/><image href="${src}" x="${size*.12}" y="${size*.12}" width="${size*.76}" height="${size*.76}"/></g>`
}
function traces(){
 return series(3,row=>{
   const y=-80+row*56
   return `<g transform="translate(-80 ${y})">
     <rect width="160" height="44" rx="5" fill="#1029a3" stroke="#93d8ff"/>
     ${stamp(['claude','codex','opencode'][row],5,4,36)}
     ${series(3,i=>`<rect x="50" y="${11+i*9}" rx="1" width="${18+(row*37+41*i+56)%83}" height="3.3" stroke="none" fill="#ecfbff" opacity="${i?.67:1}"/>`)}
     ${series(8,i=>`<path d="M${124+i*3} 33v-${3+(i+3*row)*47%13}" stroke="#b8faff" stroke-width="1.8"/>`)}
   </g>`
 })
}
function routeMap(ids){
 return `<g stroke="#86ecff" stroke-width="3" stroke-dasharray="6 4"><path d="M-50 -53H50L0 42Z"/><path d="M0-53V42"/></g>${stamp(ids[0],-90,-88,72)}${stamp(ids[1],17,-88,72)}${stamp(ids[2],-40,9,80)}`
}
function consolePane(){
 return `<rect x="-88" y="-76" width="176" height="152" rx="10" fill="#0e239a" stroke="#cbffff" stroke-width="2"/><path d="M-88-51H88"/>${series(3,n=>`<circle cx="${-73+14*n}" cy="-63" r="3" fill="white"/>`)}
 <path d="M-62-23l23 23-23 23m33 0h40" stroke="#c7ffff" stroke-width="7" fill="none"/>${stamp('recall',23,-24,48)}`
}
function database(){
 return series(3,i=>`<g transform="translate(0,${38-42*i})"><circle r="54" fill="#061da7" cx="14" cy="14"/><path d="M-38 38L-24 52 52-24 38-38" fill="#061da7"/><circle r="54" fill="url(#glass)" stroke="#a5ffff" stroke-width="2"/><circle r="45" stroke="#9afcff" stroke-dasharray="3 4"/></g>`)+stamp('sqlite',-29,-75,58)
}
function matrix(){
 return series(15,j=>series(15,i=>{
   const k=(i*19+j*25+i*j*139)%37
   const h=k>31?12:k>24?6:2
   return `<g transform="translate(${(i-7)*11.5},${(j-7)*11.5})" stroke="none"><path d="M-4 4h8v-8l${h} ${h}v8h-8z" fill="#5fa9ff"/><rect x="-4" y="-4" width="8" height="8" fill="${k>29?'#e8ffff':k>17?'#63f5ff':'#0b2599'}"/></g>`
 }))
}
function excerpt(){
 return series(3,n=>`<g transform="translate(-84,${n*54-79})">
   <rect width="168" height="48" stroke="#addbff" fill="${n===1?'#8bfff1':'#102ba9'}" rx="4"/>
   <g fill="${n===1?'#0a2285':'#dff9ff'}" stroke="none">
    <circle cx="15" cy="15" r="6"/><rect x="26" y="12" width="48" height="6" rx="1"/>
    <rect x="26" y="25" width="117" height="3"/><rect x="26" y="33" width="${n*25+50}" height="3"/>
   </g>
 </g>`).concat('<g stroke="#fff" stroke-width="4" fill="none"><circle cx="59" cy="5" r="38"/><path d="M84 32l30 32" stroke-width="10"/></g>')
}
function secure(){
 return `<path d="M0-83 70-55V-8Q70 52 0 85Q-70 52-70-8V-55Z" stroke="#b9fbff" stroke-width="4" fill="#1732be"/><path d="M-26-5V-22A26 26 0 0 1 26-22V0" stroke-width="10" stroke="#99f7ff"/><rect x="-38" y="-6" width="76" height="52" rx="10" fill="#beffff"/><path d="M0 14V26" stroke="#1331ad" stroke-width="9" stroke-linecap="round"/>`
}
function fileTrail(){
 return `<path d="M-72-60V60M-72-60H-36M-72 0H-36M-72 60H-36" stroke="#ceffff" stroke-width="3"/>
 ${series(3,i=>`<circle cx="-72" cy="${i*60-60}" r="8" fill="#9cffff"/>${stamp(['cursor','codex','claude'][i],-46,i*60-81,42)}`)}
 <path d="M14-55H57L86-23V56H14Z" stroke-width="3" fill="#091483"/>
 <path d="M57-55V-23H86M30-3H70M30 10H63M30 23H71" stroke="#baffff" stroke-width="4"/>`
}
function total(){
 return `<circle r="80" fill="#0e2bb0" stroke="#90eeff" stroke-width="3"/>
   <circle r="66" stroke="#b8fcff" stroke-dasharray="3 7" stroke-width="2"/>
   <path d="M34-25V-40H-35L4 0-35 40H34V25" fill="none" stroke="#ddffff" stroke-width="10" stroke-linejoin="round"/>`
}
function people(){
 return `<path d="M-53-55H55L0 54Z" stroke="#8dffff" stroke-width="4" stroke-dasharray="6 4"/>${series(3,i=>`<g transform="translate(${[-50,50,0][i]},${i===2?50:-48})">
 <circle r="40" fill="#081780" stroke="#c5ffff" stroke-width="2"/><circle cy="-12" r="12" fill="#b0ffff"/><path d="M-22 21a22 22 0 0 1 44 0Z" fill="#86faff"/></g>`)}`
}
export function cutaway(page,parts,t){
 const surfaces={
   docs:[traces,matrix,excerpt],
   resume:[excerpt,consolePane,()=>routeMap(['codex','claude','recall'])],
   history:[fileTrail,traces,excerpt],
   usage:[()=>routeMap(['codex','claude','copilot']),database,total],
   team:[consolePane,people,secure],
   privacy:[database,secure,consolePane],
   install:[()=>routeMap(['homebrew','github','recall']),consolePane,excerpt],
   filter:[()=>routeMap(['codex','gemini','claude']),matrix,excerpt],
   agent:[()=>routeMap(['claude','cursor','codex']),excerpt,database],
   architecture:[traces,database,()=>routeMap(['recall','modelcontextprotocol','codex'])]
 }
 if(!parts.length)return ''
 const artwork=surfaces[page]||[traces,matrix,excerpt]
 const sheet='M-186 0 0-86 186 0 0 86Z'
 return `<svg class="cutaway" viewBox="0 0 540 452" fill="none" role="group" aria-label="${t('安装与搜索步骤','Installation and search steps')}">
 <defs>
   <linearGradient id="glass" x2=".8" y2="1"><stop stop-color="#8feaff"/><stop offset=".48" stop-color="#2b60ff"/><stop offset="1" stop-color="#02118a"/></linearGradient>
   <linearGradient id="edge"><stop stop-color="#48c6ff"/><stop offset=".498" stop-color="#84eaff"/><stop offset=".502" stop-color="#1768f5"/><stop offset="1" stop-color="#123bce"/></linearGradient>
   <pattern id="lattice" width="14" height="12" patternUnits="userSpaceOnUse"><path d="M0 6 7 2.7 14 6 7 9.3Z" stroke="#becfff" stroke-width=".45"/></pattern>
 </defs>
 <g stroke="#b4e0ff" opacity=".66" stroke-dasharray="4 5">
  <path d="M84 60v325M456 60v325M270 0v450"/>
  <path d="M37 137 320 7M503 137 220 7M37 308 320 438M503 308 220 438"/>
 </g>
 ${series(4,i=>`<path d="M-7 0H7M0-7V7" stroke="#b4e0ff" transform="translate(${i%2?504:36},${i<2?57:396})"/>`)}
 ${[2,1,0].filter(i=>i<parts.length).map(i=>`<g transform="translate(270,${111+i*109+Math.max(0,3-parts.length)*54})">
   <a href="#${page}/${i+1}" aria-label="${parts[i].label.replaceAll('&','&amp;').replaceAll('"','&quot;').replaceAll('<','&lt;')}" class="sheet plane-${i}" stroke="#b6eaff" tabindex="-1">
     <path d="${sheet}" transform="translate(0 11)" fill="#000d88" stroke="#2766ff"/>
     <path d="M-186 0 0 86 186 0 v9L0 95 -186 9z" fill="url(#edge)"/>
     <path d="${sheet}" fill="url(#glass)" stroke-width="1.8"/>
     <path d="${sheet}" fill="url(#lattice)" opacity=".6"/>
     <g transform="matrix(.898 .415 -.898 .415 0 0)">${artwork[i]()}</g>
     <path d="M-186 0 0 86 186 0" stroke="#e5ffff" stroke-width="2"/>
     <path d="M-186 0 0 86 186 0" class="signal" stroke="#7cfff3" stroke-width="4" stroke-dasharray="20 415"/>
     <path d="M-186 0h-25l-9-10h-20"/>
     <text x="-240" y="-17" font-size="13" stroke="none" fill="white">0${i+1}</text>
     <path d="M186 0h28l10 10h16"/>
     <circle cx="240" cy="10" fill="#9cfff8" r="3"/>
   </a>
 </g>`).join('')}
 </svg>`
}
