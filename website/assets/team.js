const slab = `
  <path d="M-98 0v11q0 4 7 8l81 42q10 5 20 0l81-42q7-4 7-8V0" fill="url(#tm-rim)" stroke="#92cdff"/>
  <path d="M-91-7l81-42q10-5 20 0L91-7q14 7 0 14L10 49q-10 5-20 0L-91 7q-14-7 0-14Z" fill="url(#tm-glass)" stroke="#d6eeff" stroke-width="1.5"/>
  <path d="M-63 28l18 9m6 3 4 2m6 3 4 2m54-2 36-18" stroke="#aeffff" stroke-width="3" stroke-linecap="round"/>`

function chip(symbol) {
  return `<use href="#tm-pane"/>
    <g transform="matrix(1 .52 -1 .52 0 0)">
      <rect x="-46" y="-46" width="92" height="92" rx="9" fill="#fff"/>
      ${symbol}
    </g>`
}

function branch(id, x, glyph) {
  const wire = `M${x} 201L350 95`
  return `<g class="tm-branch tm-${id}">
    <g fill="none" stroke="var(--tm-wire)" stroke-width="1.4">
      <path d="${wire}" transform="translate(0 10)"/>
      <path d="${wire}" transform="translate(0 -10)"/>
      <path d="${wire}" stroke-width="5" opacity=".35"/>
      <path d="${wire}" stroke-width="3" stroke="var(--tm-trace)" stroke-linecap="round" class="tm-current"/>
    </g>
    <g transform="translate(${x} 207) scale(.77)">
      <use href="#tm-foot"/>
      <use href="#tm-pane" y="13"/>
      <g class="tm-switch">${chip(`<path d="${glyph}" stroke="#1239ac" stroke-width="6" stroke-linecap="round" stroke-linejoin="round"/>`)}</g>
    </g>
  </g>`
}

function network(){
  return `<svg class="tm-network" viewBox="0 0 700 282" fill="none" aria-hidden="true">
    <defs>
      <linearGradient id="tm-rim">
        <stop stop-color="#58cbff"/><stop offset=".49" stop-color="#275eff"/><stop offset=".51" stop-color="#1535a7"/><stop offset="1" stop-color="#805df9"/>
      </linearGradient>
      <linearGradient id="tm-glass" x2=".8" y2="1">
        <stop stop-color="#a6f5ff"/><stop offset=".42" stop-color="#5595ff"/><stop offset="1" stop-color="#775aff"/>
      </linearGradient>
      <pattern id="tm-mesh" width="78" height="40" patternUnits="userSpaceOnUse">
        <path d="M0 0L78 40M0 40L78 0" stroke="var(--tm-wire)" stroke-opacity=".23" stroke-width=".8"/>
        <path d="M36 20h6m-3-3v6" stroke="#b5daff" opacity=".54"/>
      </pattern>
      <g id="tm-pane">${slab}</g>
      <g id="tm-foot" transform="translate(0 42)">
        <path d="M-122 0L0-63L122 0L0 63Z" stroke="#9ae8ff" opacity=".8" stroke-dasharray="5 5"/>
        <path d="M-105 0L0-55L105 0L0 55Z" fill="#091989" fill-opacity=".6" stroke="#91beff"/>
        <path d="M-98 0V-34M98 0V-34M0 50V16" stroke="#90daff" stroke-dasharray="3 4"/>
      </g>
    </defs>
    <path class="tm-mesh" d="M-160-90H860V380H-160Z" fill="url(#tm-mesh)"/>
    <path d="M12 151L197 56Q211 49 225 56L350 120L475 56Q489 49 503 56L688 151M83 131L350 268L617 131" stroke="var(--tm-wire)" stroke-opacity=".6" stroke-dasharray="5 7"/>
    <g fill="#bbf5ff"><circle cx="83" cy="131" r="3"/><circle cx="617" cy="131" r="3"/><circle cx="350" cy="268" r="3"/></g>
    ${branch('local',143,'M-30-24h60v37h-60zM0 13v11m-18 0h36')}
    ${branch('team',557,'M-7-26a11 11 0 1 1 0 22 11 11 0 1 1 0-22M-29 24v-5a22 16 0 0 1 44 0v5M15-25a11 11 0 0 1 0 21m7 10q10 4 10 15')}
    <g transform="translate(350 78)">
      <use href="#tm-foot" y="30"/>
      <use href="#tm-pane" y="49"/>
      <use href="#tm-pane" y="27"/>
      <g class="tm-crown">${chip('<image href="./assets/recall.svg" x="-38" y="-38" width="76" height="76"/>')}</g>
    </g>
  </svg>`
}

let active='local'
export function team(t,command){
  return `<div class="wrap tm-layout">
    <div class="tm-copy">
      <h2>Recall Team</h2>
      <h3>${t('搜索同事分享的对话','Search conversations your teammates share')}</h3>
      <p>${t('Recall 默认只查本机。另行安装兼容的 Recall Team 客户端后，同一条 <code>recall search</code> 命令也能找到同事分享的会话。','Recall searches locally by default. Install a compatible Recall Team client separately to include shared conversations in <code>recall search</code>.')}</p>
    </div>
    <figure class="tm-example" data-source="${active}">
      ${network()}
      <div class="tm-results" role="group" aria-label="${t('比较搜索范围','Compare search scopes')}">
        <button type="button" data-result="local" aria-pressed="${active==='local'}" aria-controls="tm-scope">${t('仅本机','Local only')}</button>
        <button type="button" data-result="team" aria-pressed="${active==='team'}" aria-controls="tm-scope">${t('接入 Team 后','With Team')}</button>
      </div>
      <figcaption id="tm-scope" aria-live="polite">
        <div data-scope="local" ${active==='local'?'':'inert'}>
          <p>${t('本机搜索可以离线使用。运行下面的命令，检查扩展列表里是否有 <code>team</code>。','Local search works offline. Run this command to see if the installed extensions include <code>team</code>.')}</p>
          ${command('recall ext list')}
        </div>
        <div data-scope="team" ${active==='team'?'':'inert'}>
          <p>${t('团队结果可能来自其他项目。已安装 Team 客户端时，可用这条命令查看各项目的同步状态。','Results can include other projects. If you installed the Team client, run this command to check sync status for each project.')}</p>
          ${command('recall team status')}
        </div>
      </figcaption>
    </figure>
    <p class="tm-note"><svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 11v6m0-10v2"/></svg>${t('安装 Team 后，终端界面、命令行和 MCP 都可能查询团队服务。根据操作不同，发送的内容可能包括搜索词、仓库标识或文件路径。','With Team installed, the terminal interface, CLI and MCP can contact Team. Depending on the query, they can send search terms, repository IDs or file paths.')}</p>
  </div>`
}

export function bindTeam(node,signal){
  const figure=node.querySelector('.tm-example')
  const buttons=figure.querySelectorAll('[data-result]')
  const scopes=figure.querySelectorAll('[data-scope]')
  const setSource=id=>{
    active=id
    figure.dataset.source=id
    for(const item of buttons)item.setAttribute('aria-pressed',item.dataset.result===id)
    for(const panel of scopes)panel.inert=panel.dataset.scope!==id
  }
  for(const button of buttons)button.addEventListener('click',()=>setSource(button.dataset.result),{signal})
}
