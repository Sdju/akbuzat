// One JSON-RPC request per invocation. Only protocol messages go to stdout.
let input = ''
for await (const chunk of process.stdin.setEncoding('utf8')) input += chunk
const {id, params} = JSON.parse(input)
console.log(JSON.stringify({jsonrpc: '2.0', id, result: params}))
