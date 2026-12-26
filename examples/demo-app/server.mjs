import {createServer} from 'node:http'

const server = createServer(async (req,res) => {
  if (req.method === 'POST' && req.url === '/rpc') {
    if (!process.env.AKBUZAT_SERVICE_TOKEN ||
        req.headers.authorization !== 'Bearer ' + process.env.AKBUZAT_SERVICE_TOKEN) {
      res.writeHead(403).end()
      return
    }
    try {
      let input = ''
      for await (const chunk of req.setEncoding('utf8')) {
        input += chunk
        if (input.length > 65536) throw Error()
      }
      const {id, method} = JSON.parse(input)
      if (method !== 'identity') throw Error()
      const response = await fetch(process.env.AKBUZAT_API, {
        method: 'POST',
        headers: {authorization: 'Bearer ' + process.env.AKBUZAT_TOKEN},
        body: JSON.stringify({jsonrpc: '2.0', id, method: 'self.get'})
      })
      res.writeHead(response.status, {'Content-Type':'application/json'})
      res.end(await response.text())
    } catch {
      res.writeHead(400).end()
    }
    return
  }
  res.writeHead(200, {'Content-Type':'text/plain; charset=utf-8','Cache-Control':'no-store'})
  res.end(`Akbuzat demo\npid=${process.pid}\npath=${req.url}\n`)
})

const endpoint = process.argv[2]
if (/^\d+$/.test(endpoint)) server.listen(Number(endpoint),'127.0.0.1')
else server.listen(endpoint)
