import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {execFileSync,spawn} from 'node:child_process'
import {createInterface} from 'node:readline'
import {setTimeout as wait} from 'node:timers/promises'

const dir = process.env.AKBUZAT_RUNTIME
const {url,token} = JSON.parse(readFileSync(dir+'/client.json'))
const bin = 'target/debug/akbuzat'
const cli = (...args)=>JSON.parse(execFileSync(bin,args,{encoding:'utf8',timeout:5000}))
const request = (method, params={})=>JSON.stringify({jsonrpc:'2.0',id:42,method,params})
const post = (body,auth=token)=>fetch(url,{method:'POST',body,headers:{authorization:'Bearer '+auth}})
assert.equal((await post(request('apps.list'),'bad')).status,401)
assert.equal((await (await post('{')).json()).error.code,-32700)
assert.equal((await (await post(request('bogus'))).json()).error.code,-32601)
const body=request('apps.list')
const http=await (await post(body)).json()
const https=JSON.parse(execFileSync('curl',['--noproxy','api.ak.localhost','--cacert',dir+'/caddy/pki/authorities/local/root.crt','-fsS','-H','@-','--data',body,'https://api.ak.localhost:8443/api/v1/rpc'],{input:'Authorization: Bearer '+token+'\n'}))
assert.deepEqual(https,http)
assert.deepEqual(cli('apps','list','--json'),http.result)
const stdio=execFileSync(bin,['rpc'],{input:body+'\n'+body+'\n',encoding:'utf8',timeout:5000})
assert.deepEqual(stdio.trim().split('\n').map(x=>JSON.parse(x)),[http,http])
console.log('HTTP, HTTPS, CLI, STDIO OK')
const sub=spawn(bin,['events','subscribe','demo.done'])
try {
  const lines=createInterface({input:sub.stdout})[Symbol.asyncIterator]()
  assert.equal(JSON.parse((await lines.next()).value).result,true)
  cli('events','emit','demo.done')
  assert.equal(JSON.parse((await lines.next()).value).params.topic,'demo.done')
} finally {sub.kill()}
assert.deepEqual(cli('services','call','echo.copy','--value','hello'),{value:'hello'})
const identity=cli('services','call','demo.identity')
assert.equal(identity.app,'myide')
assert.equal(identity.admin,false)
const {akbuzat}=await import('../../sdk/ts/akbuzat.ts')
const sdk=akbuzat({AKBUZAT_API:url,AKBUZAT_TOKEN:token})
const key=execFileSync(bin,['remote','init'],{encoding:'utf8'}).trim()
execFileSync(bin,['clients','pair','phone','ws://127.0.0.1:4181',key])
assert.deepEqual(await sdk.clients.qr('phone'),cli('clients','qr','phone'))
execFileSync(bin,['clients','revoke','phone'])
assert.deepEqual(await sdk.services.call('echo.copy',{ok:true}),{ok:true})
const direct=execFileSync('curl',['--noproxy','myide.ak.localhost','--cacert',dir+'/caddy/pki/authorities/local/root.crt','-so','/dev/null','-w','%{http_code}','--data',request('identity'),'https://myide.ak.localhost:8443/rpc'])
assert.equal(direct.toString(),'403')
console.log('SDK, events and both service transports OK')
const state=()=>cli('apps','get','myide')
const hold=spawn(bin,['lifecycle','hold','--app','myide','--ttl','2','--','node','-e','setTimeout(()=>process.exit(7),7000)'],{stdio:'inherit'})
const exit=new Promise(resolve=>hold.once('exit',resolve))
await wait(6000)
assert.equal(state().leases.length,1)
assert.equal(await exit,7)
assert.equal(state().leases.length,0)
await wait(6000)
assert.equal(state().running,false)
console.log('lease renewal, exit code, release and shutdown OK')
