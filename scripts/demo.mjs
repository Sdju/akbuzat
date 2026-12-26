import {createServer} from 'node:http'

const server = createServer((req,res) => {
  res.writeHead(200, {'Content-Type':'text/plain; charset=utf-8','Cache-Control':'no-store'})
  res.end(`Akbuzat demo\npid=${process.pid}\npath=${req.url}\n`)
})

const endpoint = process.argv[2]
if (/^\d+$/.test(endpoint)) server.listen(Number(endpoint),'127.0.0.1')
else server.listen(endpoint)
