#!/usr/bin/env node
// A MySQL-aware TCP proxy that reproduces issue #91: a server (or account) with no usable
// `INFORMATION_SCHEMA`. Every statement that names `information_schema` is answered with
//
//   1049 - Unknown database 'information_schema'
//
// while the handshake, session setup, `SHOW` statements and every statement on a user table are
// forwarded to a real MySQL server unchanged. That is the shape reported by OceanBase/MyCat style
// MySQL-protocol middlewares and by a few restricted cloud accounts: Navicat browses them through
// `SHOW`, while a client that reads `information_schema.tables` / `.columns` / ... fails and cannot
// load its table or view lists.
//
// A plain MySQL 8 server cannot reproduce this with GRANT/REVOKE: `information_schema` is not
// grantable and every account can read it. Use this proxy (or a real middleware) instead.
//
// Usage (Node 18+, no npm dependencies):
//
//   1. Start a real MySQL/MariaDB (Docker is fine), e.g. 127.0.0.1:3306.
//   2. node tools/information-schema-proxy/proxy.js
//   3. In RustGrid create a MySQL connection to 127.0.0.1:13306 with the real credentials and leave
//      数据库 empty. The proxy removes the TLS capability from the greeting, so the form's default
//      "使用 TLS/SSL" (首选) stays on the plaintext protocol; do not set it to 要求, which the
//      proxy cannot decrypt.
//   4. Open a database: before the fallback the tree reports
//      `1049 - Unknown database 'information_schema'`; after it, the table/view list, the grid,
//      the table designer and the Functions tab must all load through `SHOW` statements.
//
// Environment variables:
//   LISTEN_HOST  (default 127.0.0.1)
//   LISTEN_PORT  (default 13306)
//   BACKEND_HOST (default 127.0.0.1)
//   BACKEND_PORT (default 3306)
//
// Use a `mysql_native_password` account (or a server started with `--mysql-native-password=ON`):
// the connection's authentication must complete inside the forwarded handshake, and an account
// using an auth-switch-free plugin keeps it simple.
//
// Troubleshooting: `expected to read 4 bytes, got 0 bytes at EOF` (or a bare EOF) means the proxy
// accepted the TCP connection and then closed it because it could not reach the backend. Check the
// proxy console's `proxy: cannot reach backend ...` line, and make sure BACKEND_PORT is the real
// MySQL port (the proxy defaults to 3306, while a Docker mapping or a second instance may be on
// another port). The proxy also answers such failures with MySQL error 2003 so RustGrid shows the
// reason instead of the EOF.

const net = require('node:net');

const LISTEN_HOST = process.env.LISTEN_HOST ?? '127.0.0.1';
const LISTEN_PORT = Number(process.env.LISTEN_PORT ?? 13306);
const BACKEND_HOST = process.env.BACKEND_HOST ?? '127.0.0.1';
const BACKEND_PORT = Number(process.env.BACKEND_PORT ?? 3306);

const COM_QUIT = 0x01;
const COM_INIT_DB = 0x02;
const COM_QUERY = 0x03;
const COM_STMT_PREPARE = 0x16;

const CLIENT_SSL = 0x0800;

function frame(payload, sequence) {
  const packet = Buffer.alloc(4 + payload.length);
  packet.writeUIntLE(payload.length, 0, 3);
  packet[3] = sequence;
  payload.copy(packet, 4);
  return packet;
}

function errorPacket(sequence, code, state, message) {
  const text = Buffer.from(message, 'utf8');
  const payload = Buffer.alloc(9 + text.length);
  payload[0] = 0xff;
  payload.writeUInt16LE(code, 1);
  payload[3] = 0x23; // '#'
  payload.write(state, 4, 'ascii');
  text.copy(payload, 9);
  return frame(payload, sequence);
}

/** Whether `sql` asks for the hidden system catalog. */
function namesInformationSchema(sql) {
  return /information_schema/i.test(sql);
}

/**
 * One accepted client: relay the backend bytes, but answer the catalog statements itself.
 *
 * The client packets stay opaque until the login handshake finished. The server stream is parsed
 * packet by packet only to follow that state: greeting → auth result → optional auth switch →
 * ready. After that every client packet is a command. The greeting's TLS capability is cleared on
 * the way through, so a client with TLS "preferred" (RustGrid's default) does not switch to TLS,
 * which the proxy could not inspect.
 */
function serve(client, backend) {
  let stage = 'greeting';
  let expectAuthPacket = false;
  let serverBuffer = Buffer.alloc(0);
  let clientBuffer = Buffer.alloc(0);

  const fail = (sequence) => {
    if (!client.destroyed) {
      client.write(
        errorPacket(sequence, 1049, '42000', "Unknown database 'information_schema'"),
      );
    }
  };

  const inspectServerPacket = (payload) => {
    if (stage === 'greeting') {
      stage = 'auth_result';
      return;
    }
    if (stage === 'auth_result' || stage === 'auth_switch') {
      const header = payload[0];
      if (header === 0x00) {
        stage = 'ready';
      } else if (header === 0xff) {
        stage = 'failed';
      } else if (header === 0xfe) {
        // AuthSwitchRequest: the next client packet is auth data, not a command.
        stage = 'auth_switch';
        expectAuthPacket = true;
      } else {
        // 0x01 AuthMoreData (caching_sha2 fast auth) keeps the handshake open.
        stage = 'auth_result';
      }
    }
  };

  /** The greeting without `CLIENT_SSL`, so the client stays on the plaintext protocol. */
  const plaintextGreeting = (payload) => {
    const copy = Buffer.from(payload);
    const versionEnd = copy.indexOf(0, 1);
    if (versionEnd < 0) return copy;
    const lowAt = versionEnd + 1 + 4 + 8 + 1;
    if (lowAt + 2 <= copy.length) {
      copy.writeUInt16LE(copy.readUInt16LE(lowAt) & ~CLIENT_SSL, lowAt);
    }
    return copy;
  };

  backend.on('data', (chunk) => {
    serverBuffer = Buffer.concat([serverBuffer, chunk]);
    while (serverBuffer.length >= 4) {
      const length = serverBuffer.readUIntLE(0, 3);
      if (serverBuffer.length < 4 + length) break;
      const packet = serverBuffer.subarray(0, 4 + length);
      const payload = serverBuffer.subarray(4, 4 + length);
      serverBuffer = serverBuffer.subarray(4 + length);

      if (stage === 'greeting') {
        const greeting = plaintextGreeting(payload);
        client.write(frame(greeting, packet[3]));
        inspectServerPacket(greeting);
      } else {
        client.write(packet);
        inspectServerPacket(payload);
      }
    }
  });

  client.on('data', (chunk) => {
    clientBuffer = Buffer.concat([clientBuffer, chunk]);
    while (clientBuffer.length >= 4) {
      const length = clientBuffer.readUIntLE(0, 3);
      if (clientBuffer.length < 4 + length) break;
      const packet = clientBuffer.subarray(0, 4 + length);
      const payload = clientBuffer.subarray(4, 4 + length);
      clientBuffer = clientBuffer.subarray(4 + length);

      if (stage !== 'ready' || expectAuthPacket) {
        expectAuthPacket = false;
        backend.write(packet);
        continue;
      }

      const command = payload[0];
      if (command === COM_QUIT) {
        backend.write(packet);
        return;
      }
      if (command === COM_QUERY || command === COM_STMT_PREPARE) {
        const sql = payload.subarray(1).toString('utf8');
        if (namesInformationSchema(sql)) {
          console.error(
            `${command === COM_STMT_PREPARE ? 'prepare' : 'query'} denied (1049): ${sql.slice(0, 160)}`,
          );
          fail(1);
          continue;
        }
      }
      if (command === COM_INIT_DB) {
        const database = payload.subarray(1).toString('utf8');
        if (namesInformationSchema(database)) {
          console.error(`USE denied (1049): ${database}`);
          fail(1);
          continue;
        }
      }
      backend.write(packet);
    }
  });

  for (const socket of [client, backend]) {
    socket.on('error', () => socket.destroy());
    socket.on('close', () => {
      client.destroy();
      backend.destroy();
    });
  }
}

const server = net.createServer((client) => {
  client.setNoDelay(true);
  const peer = `${client.remoteAddress}:${client.remotePort}`;
  console.log(`client ${peer} -> ${BACKEND_HOST}:${BACKEND_PORT}`);
  const backend = net.connect({ host: BACKEND_HOST, port: BACKEND_PORT });
  backend.setNoDelay(true);
  backend.once('connect', () => serve(client, backend));
  backend.once('error', (error) => {
    // A raw close leaves the client with a bare EOF (`expected to read 4 bytes, got 0 bytes`),
    // which hides the actual problem. Answer the handshake with a server error packet too.
    const message = `proxy: cannot reach backend ${BACKEND_HOST}:${BACKEND_PORT}: ${error.message}`;
    console.error(message);
    if (!client.destroyed) {
      client.write(errorPacket(0, 2003, 'HY000', message));
      client.end();
    }
  });
});

server.listen(LISTEN_PORT, LISTEN_HOST, () => {
  console.log(
    `information-schema proxy listening on ${LISTEN_HOST}:${LISTEN_PORT} -> ${BACKEND_HOST}:${BACKEND_PORT}`,
  );
});
