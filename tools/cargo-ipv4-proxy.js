// Local IPv4-only CONNECT proxy for cargo (crates.io).
// Cargo's bundled libcurl fails to connect in this environment (tries the
// unreachable AAAA path); curl.exe/node resolve IPv4 and work. This tunnels
// cargo's HTTPS through an IPv4-forced path.
const http = require('http');
const net = require('net');
const dns = require('dns');

dns.setDefaultResultOrder('ipv4first');

const PORT = Number(process.env.PROXY_PORT || 8877);

const server = http.createServer((req, res) => {
  res.writeHead(400, { 'Content-Type': 'text/plain' });
  res.end('CONNECT only\n');
});

server.on('connect', (req, clientSocket, head) => {
  const [host, portRaw] = String(req.url).split(':');
  const port = Number(portRaw) || 443;
  dns.lookup(host, { family: 4 }, (err, address) => {
    if (err) {
      console.error(`[proxy] dns fail ${host}: ${err.code}`);
      clientSocket.end('HTTP/1.1 502 Bad Gateway\r\n\r\n');
      return;
    }
    const upstream = net.connect({ host: address, port }, () => {
      clientSocket.write('HTTP/1.1 200 Connection Established\r\n\r\n');
      if (head && head.length) upstream.write(head);
      upstream.pipe(clientSocket);
      clientSocket.pipe(upstream);
    });
    upstream.on('error', (e) => {
      console.error(`[proxy] upstream ${host} (${address}): ${e.code}`);
      clientSocket.destroy();
    });
    clientSocket.on('error', () => upstream.destroy());
  });
});

server.listen(PORT, '127.0.0.1', () => {
  console.log(`[proxy] listening on 127.0.0.1:${PORT} (ipv4-only)`);
});
