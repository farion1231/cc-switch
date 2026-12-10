// Loopback-only fault injection in front of a separately running WebDAV/S3 server.
import http from "node:http";
const [port, target] = process.argv.slice(2);
let fault = null;
const calls = [];
http
  .createServer(async (request, response) => {
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    const body = Buffer.concat(chunks);
    if (request.url === "/__control") {
      if (request.method === "POST") {
        fault = JSON.parse(body);
        calls.length = 0;
      }
      response.setHeader("content-type", "application/json");
      response.end(JSON.stringify(calls));
      return;
    }
    calls.push({
      method: request.method,
      path: request.url,
      bytes: body.length,
    });
    const match =
      fault &&
      (!fault.method || fault.method === request.method) &&
      request.url.includes(fault.path ?? "");
    if (match && fault.mode === "offline") {
      request.socket.destroy();
      return;
    }
    if (match && fault.mode === "reject") {
      response.writeHead(503);
      response.end("Injected storage outage");
      return;
    }
    const upstream = http.request(
      new URL(request.url, target),
      {
        method: request.method,
        headers: request.headers,
      },
      async (incoming) => {
        const parts = [];
        for await (const part of incoming) parts.push(part);
        const bytes = Buffer.concat(parts);
        if (match && fault.mode === "lost-response") {
          request.socket.destroy();
          return;
        }
        if (match && fault.mode === "tamper" && bytes.length)
          bytes[bytes.length - 1] ^= 1;
        response.writeHead(incoming.statusCode, incoming.headers);
        response.end(bytes);
      },
    );
    upstream.on("error", () => {
      response.writeHead(502);
      response.end("Storage unavailable");
    });
    upstream.end(body);
  })
  .listen(Number(port), "127.0.0.1");
