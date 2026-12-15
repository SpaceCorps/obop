// A TCP proxy in front of PostgreSQL that counts, for every client connection, how often the client waits for the
// server, and that can hold every chunk for DELAY_MS in each direction (so a wait costs 2 x DELAY_MS more).
// It is the counter behind the numbers of D108 (docs/DECISIONS.md) and "What a start costs" (docs/DEPLOY.md).
//
// It counts a PLAIN connection: PostgreSQL's protocol without TLS. Connect with `sslmode=disable` (in the database
// address of the process). When the server answers an SSLRequest with 'S' (a TLS handshake follows, which this file
// cannot read) the proxy prints an error and exits with status 2 instead of counting nothing.
//
// A WAIT is a client message that the client cannot go on without the server's answer to:
//   - a simple Query ('Q'), and a Sync ('S') -- except a Sync that ends a flight of Close messages ('C') only: the driver
//     sends Close and Sync for a statement it has dropped, and nobody waits for the answer;
//   - the start-up message, the SSLRequest and a password message ('p'): the waits of making the connection, kept apart
//     (`handshake`), because how many there are depends on the server's way of logging in.
// Also counted: `msgs` (every Sync and every simple Query, waited for or not), `closes` (the Close+Sync flights nobody
// waits for), `named_parse` (statements prepared under a name), `switches` (a chunk from the server that follows a
// chunk from the client) and `flights` (a chunk from the client that follows one from the server, plus the first).
//
// Run (node 18 or later; the file is .cjs because the repository's package.json says "type": "module"):
//   LISTEN_PORT=5611 TARGET_PORT=5432 [TARGET_HOST=127.0.0.1] [DELAY_MS=0] [LISTEN_HOST=127.0.0.1] OUT=counts.jsonl \
//     node crates/obop/examples/start_bench/count-proxy.cjs
// then give the build a database address that goes through LISTEN_PORT (and says sslmode=disable). One JSON line is
// appended to OUT when a connection closes; add up the lines of one run: `waits` over statements, `handshake` of
// making the connections, `msgs`, `closes`. Run it in a container or on Linux for DELAY_MS above 0: Windows timers
// round a delay up to 15 ms. With DELAY_MS=0 chunks are passed on at once, with no timer.
//
// In a container LISTEN_HOST must be 0.0.0.0 (the default 127.0.0.1 is the container's own loopback, which a published
// port does not reach) and TARGET_HOST must be the database's address as seen from the container (host.docker.internal
// for a database on the host, or the name of the database's service). One complete command, from the repository root,
// for a database on the host's port 5432, a delay of 3 ms, the counts in ./counts.jsonl and the proxy on port 5611:
//   docker run --rm --add-host=host.docker.internal:host-gateway -p 127.0.0.1:5611:5611 \
//     -v "$PWD/crates/obop/examples/start_bench":/app:ro -v "$PWD":/out \
//     -e LISTEN_HOST=0.0.0.0 -e LISTEN_PORT=5611 -e TARGET_HOST=host.docker.internal -e TARGET_PORT=5432 \
//     -e DELAY_MS=3 -e OUT=/out/counts.jsonl node:24-bookworm-slim node /app/count-proxy.cjs
// (in Git Bash on Windows set MSYS_NO_PATHCONV=1 and write $(pwd -W) for $PWD). Then point the process at port 5611.
const net = require('net');
const fs = require('fs');
const DELAY = Number(process.env.DELAY_MS || 0);
const THOST = process.env.TARGET_HOST || '127.0.0.1';
const TPORT = Number(process.env.TARGET_PORT);
const LPORT = Number(process.env.LISTEN_PORT);
const LHOST = process.env.LISTEN_HOST || '127.0.0.1';
const OUT = process.env.OUT;
if (!TPORT || !LPORT || !OUT) {
  console.error('set LISTEN_PORT, TARGET_PORT and OUT');
  process.exit(2);
}
let n = 0;
net.createServer((c) => {
  const id = ++n;
  const t0 = Date.now();
  const s = net.connect(TPORT, THOST);
  c.setNoDelay(true); s.setNoDelay(true);
  const k = { id, waits: 0, handshake: 0, msgs: 0, syncs: 0, queries: 0, closes: 0, named_parse: 0, switches: 0, flights: 0, c2s_bytes: 0, s2c_bytes: 0, dur_ms: 0 };
  let last = '';
  let buf = Buffer.alloc(0);
  let started = false;      // the start-up message has been seen
  let askedTls = false;     // an SSLRequest was sent and the server's one-byte answer has not come yet
  let onlyClose = true;     // the messages since the last Sync are Close messages only
  let closed = false;
  const done = () => {
    if (closed) return; closed = true;
    k.dur_ms = Date.now() - t0;
    fs.appendFileSync(OUT, JSON.stringify(k) + '\n');
  };
  const parse = () => {
    for (;;) {
      if (!started) {
        if (buf.length < 8) return;
        const len = buf.readUInt32BE(0);
        const code = buf.readUInt32BE(4);
        if (buf.length < len) return;
        buf = buf.subarray(len);
        k.handshake++;                          // the SSLRequest, then the start-up message
        if (code === 80877103) askedTls = true; // an SSLRequest: the server answers 'S' or 'N'
        else started = true;                    // not an SSLRequest: this is the start-up message
        continue;
      }
      if (buf.length < 5) return;
      const t = String.fromCharCode(buf[0]);
      const len = buf.readUInt32BE(1);
      if (buf.length < 1 + len) return;
      const body = buf.subarray(5, 1 + len);
      buf = buf.subarray(1 + len);
      if (t === 'p') k.handshake++;
      else if (t === 'Q') { k.queries++; k.msgs++; k.waits++; onlyClose = true; }
      else if (t === 'S') {
        k.syncs++; k.msgs++;
        if (onlyClose) k.closes++; else k.waits++;
        onlyClose = true;
      } else if (t === 'C' || t === 'X') { /* Close keeps `onlyClose`; Terminate is not a wait */ }
      else {
        onlyClose = false;
        if (t === 'P' && body.length > 0 && body[0] !== 0) k.named_parse++;
      }
    }
  };
  const pass = (from, to, dir) => {
    from.on('data', (d) => {
      if (dir === 'c2s') {
        k.c2s_bytes += d.length;
        if (last !== 'c2s') k.flights++;
        last = 'c2s';
        buf = Buffer.concat([buf, d]); parse();
      } else {
        if (askedTls) {
          askedTls = false;
          if (d[0] === 0x53) { // 'S': the server will speak TLS from here on
            console.error('TLS connection: connect with sslmode=disable; this counter reads plain PostgreSQL protocol only');
            process.exit(2);
          }
        }
        k.s2c_bytes += d.length;
        if (last === 'c2s') k.switches++;
        last = 's2c';
      }
      if (DELAY === 0) { if (!to.destroyed) to.write(d); }
      else setTimeout(() => { if (!to.destroyed) to.write(d); }, DELAY);
    });
    from.on('end', () => setTimeout(() => { if (!to.destroyed) to.end(); }, DELAY));
    from.on('error', () => { to.destroy(); done(); });
    from.on('close', () => { setTimeout(done, DELAY + 5); });
  };
  pass(c, s, 'c2s');
  pass(s, c, 's2c');
}).listen(LPORT, LHOST, () => console.log(`count-proxy on ${LHOST}:${LPORT} -> ${THOST}:${TPORT}, delay ${DELAY} ms each way`));
