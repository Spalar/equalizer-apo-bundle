import { defineConfig, type ViteDevServer } from 'vite'

const server = {
  port: 3000,
  host: '0.0.0.0',
  allowedHosts: ['app'],
  cors: false,
  proxy: { '/api': 'http://rust:4174' },
}

// Register before Vite's proxy, which can end the response before page middleware.
function securityHeaders({middlewares}: Pick<ViteDevServer,'middlewares'>) {
  middlewares.use((request,response,next)=>{
    response.setHeader('Content-Security-Policy', "default-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'")
    response.setHeader('X-Content-Type-Options','nosniff')
    if (!request.url?.startsWith('/api/')) return next()
    const limit = 64 * 1024
    function reject(status:number,error:string) {
      response.writeHead(status,{'Content-Type':'application/json'})
      response.end(JSON.stringify({error}))
    }
    if (Number(request.headers['content-length'])>limit) {
      request.resume()
      return reject(413,'Request body exceeds 64 KiB.')
    }
    // The simulator requires Content-Length and cannot decode chunked bodies.
    if (request.headers['transfer-encoding']) {
      let bytes = 0
      request.on('data',(chunk:Uint8Array)=>{
        bytes += chunk.byteLength
        if (bytes>limit && !response.writableEnded) reject(413,'Request body exceeds 64 KiB.')
      })
      request.on('end',()=>{
        if (!response.writableEnded) reject(411,'Send JSON with a Content-Length header.')
      })
      return
    }
    next()
  })
}

export default defineConfig({
  server, preview: server,
  plugins: [{name:'security-headers', configureServer:securityHeaders, configurePreviewServer:securityHeaders}],
})
