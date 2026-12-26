import {spawn, execFileSync} from 'node:child_process'
import {readFileSync} from 'node:fs'
import {X509Certificate, createHash} from 'node:crypto'
import {setTimeout as wait} from 'node:timers/promises'
import assert from 'node:assert/strict'

const dir = process.argv[2]
const profile = dir + '/chromium'
const host = "myide.ak.localhost"
const url = 'https://' + host + ':8443/src/main.rs?line=2'
const ca = dir + '/caddy/pki/authorities/local/root.crt'
const cert = new X509Certificate(readFileSync(dir+'/caddy/certificates/local/wildcard_.ak.localhost/wildcard_.ak.localhost.crt'))
const pin = createHash('sha256').update(cert.publicKey.export({type:'spki',format:'der'})).digest('base64')
execFileSync('python3',['scripts/native-host.py',dir,profile])
const curl = (...args) => execFileSync('curl',['--noproxy',host,'--cacert',ca,'-sS',...args,url],{encoding:'utf8'})
assert.equal(curl('-o','/dev/null','-w','%{http_code}'),'403')
const ext = process.cwd() + '/apps/extension'
const browser = spawn('chromium',['--headless','--no-first-run','--disable-background-networking',
  '--user-data-dir='+profile,'--load-extension='+ext,'--disable-extensions-except='+ext,
  '--remote-debugging-pipe','--ignore-certificate-errors-spki-list='+pin,'about:blank'],
  {stdio:['ignore','ignore','inherit','pipe','pipe'],env:{...process.env,XDG_CONFIG_HOME:dir}})
let sequence=0, buffer=''
const callbacks = new Map()
browser.stdio[4].on('data',chunk=>{
  buffer+=chunk
  const messages=buffer.split('\0')
  buffer=messages.pop()
  for (const message of messages){
    const data=JSON.parse(message)
    callbacks.get(data.id)?.(data)
    callbacks.delete(data.id)
  }
})
function send(method,params={},sessionId){
  return new Promise((resolve,reject)=>{
    const id=++sequence
    callbacks.set(id, data=>data.error?reject(Error(data.error.message)):resolve(data.result))
    browser.stdio[3].write(JSON.stringify({id,method,params,sessionId})+'\0')
  })
}
async function open(){
  const {targetId}=await send('Target.createTarget',{url})
  const {sessionId}=await send('Target.attachToTarget',{targetId,flatten:true})
  for(let i=0;i<80;i++){
    await wait(100)
    const {result}=await send('Runtime.evaluate',{expression:'document.body?.innerText'},sessionId)
    if(result.value?.includes('pid='))return {targetId,body:result.value}
  }
  throw Error('demo not loaded')
}
function assertStopped(body){
  const pid=Number(body.match(/pid=(\d+)/)[1])
  assert.throws(()=>process.kill(pid,0),{code:"ESRCH"})
  assert.equal(curl("-o","/dev/null","-w","%{http_code}"),"403")
}
const lifecycle=(op,...args)=>JSON.parse(execFileSync('target/debug/akbuzat',
  ['lifecycle',op,'--app','myide',...args],{env:{...process.env,AKBUZAT_RUNTIME:dir}}))
const timer=setTimeout(()=>{browser.kill(); process.exitCode=1},50000)
try {
  const [a,b]=await Promise.all([open(),open()])
  console.log(a.body)
  assert.equal(a.body,b.body)
  assert.match(a.body,/path=\/src\/main.rs\?line=2/)
  assert.equal(curl(),a.body)
  await send('Target.closeTarget',{targetId:a.targetId})
  await wait(6000)
  assert.equal(curl(),b.body)
  await send('Target.closeTarget',{targetId:b.targetId})
  await wait(1000)
  const restored = await open()
  assert.equal(restored.body,b.body)
  await wait(5500)
  assert.equal(curl(),b.body)
  await send('Target.closeTarget',{targetId:restored.targetId})
  await wait(6500)
  assertStopped(b.body)
  const next = await open()
  assert.notEqual(next.body,b.body)
  console.log(next.body)
  const lease=lifecycle('hold','--reason','browser test','--ttl','20')
  await send('Target.closeTarget',{targetId:next.targetId})
  await wait(6500)
  assert.equal(curl(),next.body)
  assert.equal(lifecycle('release',lease.id),true)
  await wait(6000)
  assertStopped(next.body)
  console.log('PASS')
} finally {
  clearTimeout(timer)
  browser.kill()
}
