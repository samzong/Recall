import {mark} from './brands.js'

export const hosts=[['codex','Codex'],['claude','Claude Code'],['cursor','Cursor']]
const cli=id=>id==='cursor'?'cursor-agent':id
export const register=id=>'recall mcp install --agent '+cli(id)
const paths={
 local:'M5 4h14v4H5zM3 13h18v7H3zM5 4l-2 9M19 4l2 9M7 16.5h.1m3.5 0h.1',
 remote:'M7 18a5 5 0 0 1-.8-9.95A6.25 6.25 0 0 1 18 9a4.5 4.5 0 0 1 0 9M9 14l3-3 3 3m-3-3v10',
 share:'M9 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0ZM21 5a3 3 0 1 1-6 0 3 3 0 1 1 6 0ZM21 19a3 3 0 1 1-6 0 3 3 0 1 1 6 0ZM8.6 10.5l6.8-4m-6.8 7 6.8 4',
 handoff:'M3 5h3c6 0 6 14 12 14h3m-3-3 3 3-3 3M3 19h3c2 0 3-2 4-4m4-6c1-2 2-4 4-4h3m-3-3 3 3-3 3',
 history:'M5 12V3h10l4 4v14h-6M14 3v5h5M10 17a3.75 3.75 0 1 1-7.5 0 3.75 3.75 0 1 1 7.5 0ZM6.25 15v2l1 1',
 team:'M3 20v-1a6 6 0 0 1 12 0v1M12.5 7.5a3.5 3.5 0 1 1-7 0 3.5 3.5 0 0 1 7 0M16 4a3.5 3.5 0 0 1 .5 7M17.5 14c3 .8 3.5 3.5 3.5 6',
 laptop:'M4 5h16v12H4zM4 17l-2 2.5h20L20 17M11 8h2',
 display:'M3 4h18v13H3zM8 21h8m-4-4v4',
 html:'M2 4h20v16H2zM2 8h20M5 6h.1M8 6h.1M9 12l-2 2 2 2m6-4 2 2-2 2',
 file:'M5 3h9l5 5v13H5zM14 3v5h5M9 12h6m-6 4h6',
 chat:'M20 12c0 4-3.8 7-8.5 7a10 10 0 0 1-4-.8L3 20l1.4-4.5A8 8 0 0 1 3 11C3 6.4 7 3 11.5 3S20 6.4 20 11ZM8 9h7m-7 4h4',
 lock:'M5 10h14v11H5ZM8 10V7a4 4 0 0 1 8 0v3m-4 5v2',
 store:'M4 7a8 3 0 1 0 16 0 8 3 0 1 0-16 0M4 7v10a8 3 0 0 0 16 0V7M4 12a8 3 0 0 0 16 0',
}
const glyph=(name,size=18)=>`<svg width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${size>22?1.35:1.65}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${paths[name]}"/></svg>`

export function menu(t,icon){
 return [
  ['features',icon('search'),t('会话搜索','Search')],
  ['usage',icon('usage'),t('用量统计','Usage')],
  ['remote-sync',glyph('remote'),t('跨设备同步','Remote sync'),t('远程同步','Sync')],
  ['local',glyph('local'),t('仅在本机','Local only'),t('仅在本机','Local')],
  ['share',glyph('share'),t('分享对话','Share')],
  ['handoff',glyph('handoff'),t('切换助手','Handoff')],
  ['mcp',mark('modelcontextprotocol',17),'MCP'],
  ['history',glyph('history'),t('文件记录','File history'),t('文件记录','Files')],
  ['team',glyph('team'),'Recall Team','Team']
 ]
}

function wire(){
 const traces=Array.from({length:5},(_,i)=>{
   const offset=(i-2)*8,turn=Math.abs(offset)
   const path=`M0 24h${12+i*3}l${turn} ${offset}H${108-turn-i*3}l${turn} ${-offset}H120`
   return `<path d="${path}" class="traces"/><path class="flow" d="${path}" pathLength="100" stroke-dasharray="4 96" style="animation-delay:-${i*.43}s"/>`
 }).join('')
 return `<svg viewBox="0 0 120 48" class="wire" aria-hidden="true" stroke="currentColor" fill="none">${traces}</svg>`
}
const channel=wire()
function diagram(nodes){
 return `<div class="circuit">${nodes.map(([name,label])=>`<div>${paths[name]?glyph(name,31):mark(name,31)}<span>${label}</span></div>`).join(channel)}</div>`
}
const keys=(...labels)=>labels.map(label=>`<kbd>${label}</kbd>`).join(' → ')
export function panelContent(t,icon,choices){
 const guide=(to,label)=>`<a href="#${to}">${label}${icon('arrow',15)}</a>`
 function story(key,label,link,steps){
   return `<div class="walkthrough">
    <div class="walk-top"><div>${key==='history'?mark('modelcontextprotocol',17):icon('terminal',17)}${steps.map((item,i)=>`<code data-state="${key}" data-value="${i}" ${i?'hidden':''}>${item[4]||label}</code>`).join('')}</div>${guide(...link)}</div>
    ${steps.map(([,nodes,title,copy],i)=>`<div class="walk-step" data-state="${key}" data-value="${i}" ${i?'hidden':''}>
     ${diagram(nodes)}<h2>${title}</h2><p>${copy}</p>
    </div>`).join('')}
    <div class="walk-bottom">${choices(key,steps.map(s=>s[0]),label)}</div>
   </div>`
 }
 const local=['laptop',t('本机','Computer')],index=['sqlite','SQLite'],recall=['recall','Recall']
 const team=['team','Recall Team'],session=['chat',t('对话原文','Messages')]
 const archive=['store',t('私有存储','Storage')]
 const mcp=['modelcontextprotocol','MCP']
 const file=['file','src/main.rs']
 const remote=[local,archive,['display',t('另一台电脑','Second PC')]]
 const tools=hosts
 return {
  'remote-sync':story('remote','recall remote connect',['remote-sync',t('配置同步','Set up sync')],[
   [t('连接存储','Connect'),remote,t('在另一台电脑上搜索同一批对话','Search the same sessions on two computers'),t('在两台电脑上分别运行 <code>recall remote connect</code>，选择同一个私有存储桶和目录，再各自指定允许上传的项目。连接时只保存设置。','Run <code>recall remote connect</code> on both computers. Choose the same private bucket and folder. Select projects for each computer. This saves the configuration without uploading sessions.')],
   [t('同步会话','Sync sessions'),remote,t('同步后，另一台电脑能查到什么？','What can you open on the second computer?'),t('先在第一台电脑运行 <code>recall remote sync</code>，再到第二台运行。每次都能上传和下载会话。同步来的副本可以搜索、阅读，原工具的运行状态留在原机。','Run <code>recall remote sync</code> on the first computer, then on the second. Each run can upload and download sessions. You can search the copies. The original tool’s runtime state stays on the first computer.'),'recall remote sync']
  ]),
  local:story('offline','recall session list',['session-list',t('会话列表','Sessions')],[
   [t('离线搜索','Offline search'),[['file',t('会话文件','Session files')],index,['lock',t('本机查询','Local query')]],t('断开网络，仍能找回原话','Search offline on your computer'),t('Recall 把编程工具留下的对话编入本机 SQLite 索引。离线搜索不需要插件或 API 密钥。只想在本机使用时，请关闭 Team、远程同步、Agent 接入和公开分享。','Recall indexes session files in a local SQLite database. Offline search needs no plugin or API key. For local use only, leave Team, remote sync, agent connections and publishing off.')],
   [t('跨项目查找','All projects'),[local,index,session],t('只查本机索引，跳过 Team','Search all indexed projects without querying Team'),t('运行 <code>recall session list --local-only --project all</code>。即使装了 Team 客户端，这条命令也只读本机索引。用 <code>--query</code> 加上你记得的词。','Run <code>recall session list --local-only --project all</code>. This command reads the local index even with Team installed. Add <code>--query</code> followed by a keyword.')]
  ]),
  share:story('publish','recall session share',['session-share',t('分享与下线','Sharing guide')],[
   [t('本机预览','Preview locally'),[session,recall,['html',t('本机预览','Local preview')]],t('先看一遍对方会读到什么','Preview the conversation before you share it'),t('在 Recall 选中对话，按 '+keys('Enter','v')+' 在本机预览。检查消息、文件路径和工具输出。预览留在本机。','Select a conversation in Recall. Press '+keys('Enter','v')+' to preview it on this computer. Review the messages, file paths and tool output.')],
   [t('公开链接','Public link'),[['html',t('分享页','HTML page')],['remote','Cloudflare'],['share','URL']],t('任何拿到链接的人都能阅读','Anyone with the link can read the conversation'),t('确认内容可以公开后，再按指南配置 Cloudflare Pages 并发布。需要下线时用 <code>recall share unpublish</code>。别人已保存的副本无法收回。','Only publish material you can make public. Follow the guide to set up Cloudflare Pages. Use <code>recall share unpublish</code> to remove the page. Readers can keep their copies.')]
  ]),
  handoff:story('transfer','recall session handoff',['session-handoff',t('交接指南','Handoff guide')],[
   [t('换个助手','Switch tools'),[tools[1],recall,tools[0]],t('把 Claude Code 里的问题交给 Codex','Pass a question from Claude Code to Codex'),t('选中对话，按 '+keys('Enter','h')+' 选择已安装的助手，确认后开一段新对话。新助手会收到会话信息、最后一条请求的前 1,000 个字符和查阅原文的方法。','Press '+keys('Enter','h')+' and choose an installed tool. Confirm to start a new session. It receives session details, up to 1,000 characters of your last request and instructions to retrieve the original messages.')],
   [t('原工具续聊','Resume'),[tools[0],recall,tools[0]],t('回到原来的同一段对话','Reopen the original session'),t('在列表中选中对话，按 <kbd>Ctrl+R</kbd> 检查启动命令，再确认。需要在本机安装原工具并保留可恢复的原始会话。'+guide('session-resume',t('恢复会话','Resume guide')),'Select a conversation and press <kbd>Ctrl+R</kbd>. Review the command before you confirm. You need the original tool and a supported local session. '+guide('session-resume','Resume guide')),'recall session resume']
  ]),
  mcp:story('agent','recall mcp install',['file-history/1',t('Codex 示例','Codex example')],tools.map(([id,name])=>[
   mark(id,16)+name,[[id,name],mcp,recall],t('让 '+name+' 引用过去的讨论','Ask '+name+' to quote an earlier discussion'),t('先安装 <code>'+cli(id)+'</code>，再运行 <code>recall sync --project all</code> 更新索引。确认信任这个助手后，运行 <code>'+register(id)+'</code>。MCP 只读已有索引，助手可能将原文发给模型服务。','Install <code>'+cli(id)+'</code> first. Run <code>recall sync --project all</code>. If you trust this agent, run <code>'+register(id)+'</code>. MCP reads the existing index. The agent can send messages to its model provider.')
  ])),
  history:story('history','file_history',['file-history/3',t('查看提问示例','Example request')],[
   ['file_history',[file,mcp,['history',t('读写记录','File operations')]],t('哪段对话改过这个文件？','Which session changed this file?'),t('把仓库名和文件路径交给已接入 Recall 的助手。让它通过 MCP 调用 <code>file_history</code>，区分读取和写入。聊天里提到文件名，不能证明文件改过。','Give your connected agent the repository and file path. Ask it to call <code>file_history</code> over MCP and separate reads from writes. A mention alone does not prove a change.')],
   ['get_session',[['history',t('操作记录','File operation')],recall,session],t('回到那次写入前后的讨论','Read the discussion around a write'),t('让助手根据操作记录中的会话编号调用 <code>get_session</code>，找出当时的请求和回答。接入 Team 后，查询可能把文件路径和仓库标识发给团队服务。','Ask the agent to use the session ID with <code>get_session</code> to find the request and reply. With Team enabled, a query can send the file path and repository ID to Team.'),'get_session']
  ]),
  team:story('scope','Recall Team',['blogs/recall-team',t('了解 Recall Team','About Team')],[
   [t('团队搜索','Team search'),[['laptop',t('同事的电脑','Teammate')],team,local],t('搜索同事分享的对话','Find conversations your teammates share'),t('另外安装兼容的 Team 客户端后，<code>recall search</code> 也能查到同事分享的对话。搜索词、仓库标识或文件路径可能发给 Team。团队结果可能来自其他项目。','Install a compatible Team client separately. Then <code>recall search</code> can find shared conversations across projects. Team can receive queries, repository IDs or file paths.')],
   [t('撤回会话','Retract a session'),[session,team,['lock',t('核对结果','Review status')]],t('撤回已同步到 Team 的会话','Retract a session from Team'),t('用 <code>recall session retract</code> 停止上传，并请求 Team 删除副本。检查返回的删除状态。本机原文和公开链接仍会保留。'+guide('session-retract',t('撤回指南','Retraction guide')),'Use <code>recall session retract</code> to stop uploads and request deletion from Team. Review the result. Your local copy and public links remain. '+guide('session-retract','Retraction guide')),'recall session retract']
  ])
 }
}
