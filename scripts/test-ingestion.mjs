// End to end: real Supabase Auth, PostgreSQL, Redis and h4-server, synthetic users only.
// Needs `pnpm install`, `docker compose -f docker/compose.dev.yml up -d --wait postgres`, `cargo build -p h4-server`,
// and docker, openssl, redis-server and redis-cli on PATH.
import { spawn, execFileSync } from "node:child_process";
import { generateKeyPairSync, randomBytes, createHmac, createHash, sign } from "node:crypto";
import { mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, existsSync } from "node:fs";
import { once } from "node:events";
import { createServer as createHttpsServer, request } from "node:https";
import { connect, createServer } from "node:net";
import { setTimeout as delay } from "node:timers/promises";
import { getCACertificates, setDefaultCACertificates } from "node:tls";
import assert from "node:assert/strict";
import { LOCATION_ERRORS, NEARBY_ERRORS } from "../packages/contracts/src/index.ts";
import { findNearbyProviders, sendLocation } from "../packages/sdk/src/index.ts";

const PG = process.env.H4_TEST_PG_CONTAINER ?? "h4-dev-postgres-1";
const NETWORK = process.env.H4_TEST_DOCKER_NETWORK ?? "h4-dev_default";
const PG_PORT = process.env.H4_TEST_PG_PORT ?? "55432";
const AUTH_IMAGE =
  "supabase/gotrue:v2.201.0@sha256:49df576762d43ec091612436171f39c22afc7f890252405f040541fbeaa3de0b";
const AUTHORIZATION = "20270101000000_h4_provider_authorization";

const run = randomBytes(4).toString("hex");
const db = "h4_auth_" + run;
const apiRole = "h4_api_" + run;
// Roles are cluster-wide, so each run gets its own and never changes a shared password.
const authRole = "h4_gotrue_" + run;
const authContainer = "h4-auth-" + run;
const password = () => randomBytes(18).toString("hex");
const apiPassword = password();
const authDbPassword = password();
const jwtSecret = password();
// Product backend keys: the server is given only their hashes.
const PRODUCTS = ["bhive", "recon"];
const productKey = Object.fromEntries(PRODUCTS.map((p) => [p, randomBytes(32).toString("hex")]));
const coverageRole = (product) => `h4_cov_${product}_${run}`;
const coveragePassword = password();

mkdirSync("target", { recursive: true });
const dir = mkdtempSync("target/h4-");

function psql(sql, database = db, options = {}) {
  return execFileSync(
    "docker",
    [
      ...["exec", "-i", PG, "psql", "-XqtA", "-U", "h4_admin", "-d", database],
      ...["-v", "ON_ERROR_STOP=1"],
    ],
    { input: sql, encoding: "utf8", stdio: ["pipe", "pipe", "pipe"], ...options },
  ).trim();
}
const denied = (role, sql) =>
  assert.throws(() => psql(`set role ${role}; ${sql}`), /permission denied/, `${role}: ${sql}`);
const redisCli = (...args) =>
  execFileSync("redis-cli", ["-s", dir + "/redis.sock", ...args])
    .toString()
    .trim();
const positionStored = (product, ref) =>
  redisCli("HEXISTS", `h4:v2:{${product}}:p:${ref}`, "lat") === "1";
// Ends the search warm-up without waiting a minute. The replay epoch is left alone.
const endWarmUp = () => {
  for (const product of ["BHIVE", "RECON"]) redisCli("HSET", `h4:v2:{${product}}:epoch`, "warm", "0");
};
async function positionRemoved(product, ref) {
  for (let i = 0; i < 300 && positionStored(product, ref); i++) await delay(20);
  assert.equal(positionStored(product, ref), false, "position was not removed");
}

async function freePort() {
  const probe = createServer().listen(0, "127.0.0.1");
  await once(probe, "listening");
  const { port } = probe.address();
  probe.close();
  return port;
}

const keys = generateKeyPairSync("ec", { namedCurve: "P-256" });
const signingJwk = {
  ...keys.privateKey.export({ format: "jwk" }),
  kid: "local-es256",
  alg: "ES256",
  use: "sig",
  key_ops: ["sign", "verify"],
};
let issuer, redis, server, proxy;
// Sits between the server and PostgreSQL so a database that goes silent, without closing, can be simulated.
let databaseSilent = false;
const sockets = new Set();
async function startProxy() {
  proxy = createServer((client) => {
    const upstream = connect(Number(PG_PORT), "127.0.0.1");
    for (const [from, to] of [
      [client, upstream],
      [upstream, client],
    ]) {
      sockets.add(from);
      from.on("data", (chunk) => databaseSilent || to.write(chunk));
      from.on("error", () => to.destroy());
      from.on("close", () => to.destroy());
    }
  }).listen(0, "127.0.0.1");
  await once(proxy, "listening");
  return proxy.address().port;
}

async function auth(path, body, token) {
  const response = await fetch(issuer + path, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      ...(token && { Authorization: "Bearer " + token }),
    },
    body: JSON.stringify(body ?? {}),
    signal: AbortSignal.timeout(5000),
  });
  assert.ok(response.ok, `auth ${path} returned ${response.status}`);
  return response.status === 204 ? {} : response.json();
}
async function signUp(name) {
  const credentials = { email: `${name}-${run}@example.invalid`, password: password() };
  const session = await auth("/signup", credentials);
  return { id: session.user.id, token: session.access_token, credentials };
}
async function signIn(user) {
  user.token = (await auth("/token?grant_type=password", user.credentials)).access_token;
}

// Written exactly as a product backend would: through its own role, into its own schema.
const asBackend = (schema, sql) => psql(`set role ${schema}_backend; ${sql}`);
const grantAll = (schema, user, ref) =>
  asBackend(
    schema,
    `insert into ${schema}.h4_providers (user_id, provider_ref, capacity) values ('${user.id}', '${ref}', 2);
     insert into ${schema}.h4_duty_sessions (user_id, ends_at) values ('${user.id}', now() + interval '1 hour');
     insert into ${schema}.h4_location_consents (user_id, policy_version, expires_at)
       values ('${user.id}', 'test-1', now() + interval '1 hour');`,
  );
const consent = (schema, user, lifetime) =>
  asBackend(
    schema,
    `insert into ${schema}.h4_location_consents (user_id, policy_version, expires_at)
       values ('${user.id}', 'test-1', now() + interval '${lifetime}')`,
  );
const revokeConsent = (schema, user) =>
  asBackend(
    schema,
    `update ${schema}.h4_location_consents set revoked_at = now()
       where user_id = '${user.id}' and revoked_at is null`,
  );

// Hosted mode against stand-ins for the managed services: PostgreSQL with TLS, an HTTPS issuer
// publishing its own test key, and Redis over TCP.
let hostedRedis, hostedIssuer;
const PG_TLS = "/var/lib/postgresql/h4-tls-" + run;
function certificate(name) {
  const [key, cert] = [`${dir}/${name}.key`, `${dir}/${name}.pem`];
  execFileSync(
    "openssl",
    [
      ...["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"],
      ...["-days", "1", "-subj", "/CN=h4-test", "-keyout", key, "-out", cert],
      ...["-addext", "subjectAltName=IP:127.0.0.1", "-addext", "basicConstraints=critical,CA:FALSE"],
    ],
    { stdio: "ignore" },
  );
  return { key, cert };
}
// TLS is a setting of the whole cluster, so runs take turns, and only the one that turned it on undoes it.
let tlsLock, tlsChanged;
async function lockPgTls() {
  tlsLock = spawn("docker", ["exec", "-i", PG, "psql", "-XqtA", "-U", "h4_admin", "-d", "postgres"], {
    stdio: ["pipe", "pipe", "inherit"],
  });
  tlsLock.stdin.write("select pg_advisory_lock(hashtext('h4-test-tls'));\n\\echo locked\n");
  let seen = "";
  const signal = AbortSignal.timeout(120_000);
  while (!seen.includes("locked")) seen += (await once(tlsLock.stdout, "data", { signal }))[0];
}
function resetPgTls() {
  if (!tlsChanged) return;
  for (const name of ["ssl", "ssl_cert_file", "ssl_key_file"])
    psql(`alter system reset ${name}`, "postgres");
  psql("select pg_reload_conf()", "postgres");
  execFileSync("docker", ["exec", PG, "rm", "-rf", PG_TLS]);
}
async function hosted(nearbyEnv, proxyPort) {
  const tls = certificate("hosted");
  await lockPgTls();
  tlsChanged = true;
  execFileSync("docker", ["exec", PG, "mkdir", "-p", PG_TLS]);
  execFileSync("docker", ["cp", tls.cert, `${PG}:${PG_TLS}/server.crt`]);
  execFileSync("docker", ["cp", tls.key, `${PG}:${PG_TLS}/server.key`]);
  execFileSync("docker", ["exec", "-u", "root", PG, "chown", "-R", "postgres:postgres", PG_TLS]);
  execFileSync("docker", ["exec", "-u", "root", PG, "chmod", "600", `${PG_TLS}/server.key`]);
  psql(`alter system set ssl_cert_file = '${PG_TLS}/server.crt'`, "postgres");
  psql(`alter system set ssl_key_file = '${PG_TLS}/server.key'`, "postgres");
  psql("alter system set ssl = on", "postgres");
  psql("select pg_reload_conf()", "postgres");

  const signing = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const jwks = {
    keys: [{ ...signing.publicKey.export({ format: "jwk" }), kid: "hosted", alg: "ES256", use: "sig" }],
  };
  const issuerPort = await freePort();
  const url = `https://127.0.0.1:${issuerPort}`;
  hostedIssuer = createHttpsServer(
    { key: readFileSync(tls.key), cert: readFileSync(tls.cert) },
    (req, res) => {
      res.writeHead(req.url === "/.well-known/jwks.json" ? 200 : 404);
      res.end(JSON.stringify(jwks));
    },
  );
  await new Promise((resolve) => hostedIssuer.listen(issuerPort, "127.0.0.1", resolve));

  const redisPort = await freePort();
  hostedRedis = spawn(
    "redis-server",
    [
      ...["--port", String(redisPort), "--bind", "127.0.0.1"],
      ...["--save", "", "--appendonly", "no"],
    ],
    { cwd: dir, stdio: "ignore" },
  );

  // A real Auth session, so the database's session check is the real one, re-signed by the test key.
  const person = await signUp("hosted");
  grantAll("bhive", person, "hosted-1");
  const claims = JSON.parse(Buffer.from(person.token.split(".")[1], "base64url"));
  const part = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const unsigned = `${part({ alg: "ES256", typ: "JWT", kid: "hosted" })}.${part({
    ...claims,
    iss: url,
    exp: Math.floor(Date.now() / 1000) + 600,
  })}`;
  const signature = sign("sha256", Buffer.from(unsigned), {
    key: signing.privateKey,
    dsaEncoding: "ieee-p1363",
  });
  const token = `${unsigned}.${signature.toString("base64url")}`;

  const port = await freePort();
  const env = {
    ...process.env,
    ...nearbyEnv,
    H4_ENV: "hosted",
    H4_ENABLE_INGEST: "1",
    H4_LISTEN_ADDRESS: "127.0.0.1",
    H4_PORT: String(port),
    H4_AUTH_ISSUER: url,
    H4_ISSUER_CA_FILE: tls.cert,
    H4_DATABASE_CA_FILE: tls.cert,
    H4_DATABASE_URL: `postgres://${apiRole}:${apiPassword}@127.0.0.1:${proxyPort}/${db}`,
    H4_REDIS_URL: `redis://127.0.0.1:${redisPort}`,
  };
  const exited = (child) => once(child, "exit", { signal: AbortSignal.timeout(15_000) });
  // Every refusal below must be about the certificate, not about a Redis that is still starting.
  for (let i = 0; ; i++) {
    try {
      execFileSync("redis-cli", ["-p", String(redisPort), "PING"], { stdio: "ignore" });
      break;
    } catch (error) {
      if (i === 100) throw error;
      await delay(100);
    }
  }

  const untrusted = certificate("untrusted");
  const refusedDatabase = async (overrides) => {
    server = spawn("target/debug/h4-server", [], {
      env: { ...env, ...overrides },
      stdio: ["ignore", "ignore", "pipe"],
    });
    let errors = "";
    server.stderr.on("data", (chunk) => (errors += chunk));
    const [code] = await exited(server);
    assert.notEqual(code, 0);
    // The revocation listener makes the first database connection.
    assert.match(errors, /revocation listener unavailable/);
  };
  await refusedDatabase({ H4_DATABASE_CA_FILE: untrusted.cert });
  // The certificate names 127.0.0.1 only.
  await refusedDatabase({ H4_DATABASE_URL: env.H4_DATABASE_URL.replace("@127.0.0.1:", "@localhost:") });
  console.log("ok hosted mode refuses an untrusted or wrongly named database certificate");

  const start = async (overrides) => {
    server = spawn("target/debug/h4-server", [], {
      env: { ...env, ...overrides },
      stdio: ["ignore", "pipe", "inherit"],
    });
    const [line] = await once(server.stdout, "data", { signal: AbortSignal.timeout(10_000) });
    assert.equal(line.toString().trim(), `http://127.0.0.1:${port}`);
    return line.toString().trim();
  };
  const stop = async () => {
    const stopped = exited(server);
    server.kill("SIGTERM");
    assert.deepEqual(await stopped, [0, null]);
  };
  let origin = await start({ H4_ISSUER_CA_FILE: untrusted.cert });
  const post = (path, credential, body) =>
    fetch(origin + path, {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: "Bearer " + credential },
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(8000),
    });
  const position = { lat: 26.1224, lng: -80.1373, accuracy_m: 5 };
  const unverified = await post("/v1/bhive/locations", token, {
    ...position,
    observed_at: new Date().toISOString(),
  });
  assert.equal(unverified.status, 503);
  assert.equal((await fetch(origin + "/readyz")).status, 503);
  await stop();
  console.log("ok hosted mode trusts no signing keys from an issuer it cannot verify");

  origin = await start({});
  const ready = Date.now() + 10_000;
  while ((await fetch(origin + "/readyz")).status !== 200) {
    assert.ok(Date.now() < ready, "hosted mode never became ready");
    await delay(200);
  }
  const update = await post("/v1/bhive/locations", token, {
    ...position,
    observed_at: new Date().toISOString(),
  });
  assert.equal(update.status, 200);
  assert.equal((await update.json()).accepted, true);
  execFileSync("redis-cli", [
    ...["-p", String(redisPort), "HSET", "h4:v2:{BHIVE}:epoch", "warm", "0"],
  ]);
  const search = await post("/v1/bhive/providers/nearby", productKey.bhive, {
    lat: 26.1224,
    lng: -80.1373,
    radius_m: 500,
  });
  assert.equal(search.status, 200);
  assert.deepEqual((await search.json()).providers, ["hosted-1"]);
  const connections = psql(
    `select count(*) filter (where s.ssl), count(*) filter (where not s.ssl)
     from pg_stat_activity a join pg_stat_ssl s using (pid) where a.datname = '${db}' and a.usename <> 'h4_admin'
     and a.usename <> '${authRole}'`,
  ).split("|");
  assert.ok(Number(connections[0]) > 0);
  assert.equal(connections[1], "0");
  await stop();
  console.log("ok hosted mode: verified TLS to the database and issuer, Redis over TCP");
}

try {
  // A new container restarts PostgreSQL once; only the final server listens on TCP.
  for (let i = 0; ; i++) {
    try {
      execFileSync("docker", ["exec", PG, "pg_isready", "-q", "-h", "127.0.0.1", "-U", "h4_admin"]);
      break;
    } catch (error) {
      if (i === 150) throw error;
      await delay(200);
    }
  }
  psql(`create database ${db}`, "postgres");
  psql(`alter database ${db} set search_path = public, extensions`, "postgres");
  psql(readFileSync("tests/sql/bootstrap_supabase_roles.sql", "utf8"));
  // The roles and schema that a Supabase database provides before Auth runs its own migrations.
  psql(`do $$ begin
          if not exists (select 1 from pg_roles where rolname = 'postgres') then create role postgres nologin; end if;
        end $$;
        create role ${authRole} login noinherit createrole password '${authDbPassword}';
        create schema auth authorization ${authRole};
        alter role ${authRole} in database ${db} set search_path = auth;
        grant create on database ${db} to ${authRole};`);

  const port = await freePort();
  issuer = `http://127.0.0.1:${port}`;
  const env = {
    API_EXTERNAL_URL: issuer,
    GOTRUE_API_HOST: "0.0.0.0",
    GOTRUE_API_PORT: "9999",
    GOTRUE_SITE_URL: "http://127.0.0.1:3000",
    GOTRUE_DB_DRIVER: "postgres",
    DATABASE_URL: `postgres://${authRole}:${authDbPassword}@postgres:5432/${db}`,
    GOTRUE_JWT_SECRET: jwtSecret,
    GOTRUE_JWT_KEYS: JSON.stringify([signingJwk]),
    GOTRUE_JWT_ISSUER: issuer,
    GOTRUE_JWT_AUD: "authenticated",
    GOTRUE_JWT_DEFAULT_GROUP_NAME: "authenticated",
    GOTRUE_JWT_EXP: "600",
    GOTRUE_MAILER_AUTOCONFIRM: "true",
    GOTRUE_EXTERNAL_EMAIL_ENABLED: "true",
  };
  execFileSync("docker", [
    ...["run", "-d", "--name", authContainer, "--network", NETWORK],
    ...["-p", `127.0.0.1:${port}:9999`],
    ...Object.entries(env).flatMap(([k, v]) => ["-e", `${k}=${v}`]),
    AUTH_IMAGE,
  ]);
  for (let i = 0; ; i++) {
    const healthy = await fetch(issuer + "/health").then(
      (r) => r.ok,
      () => false,
    );
    if (healthy) break;
    if (i === 150) {
      execFileSync("docker", ["logs", "--tail", "20", authContainer], { stdio: "inherit" });
      assert.fail("Supabase Auth did not start");
    }
    await delay(200);
  }

  for (const file of readdirSync("supabase/migrations").sort())
    psql(readFileSync("supabase/migrations/" + file, "utf8"));
  const up = readFileSync(`supabase/migrations/${AUTHORIZATION}.sql`, "utf8");
  psql(readFileSync(`supabase/rollbacks/${AUTHORIZATION}.down.sql`, "utf8"));
  assert.equal(psql("select to_regclass('bhive.h4_providers') is null"), "t");
  psql(up);
  console.log("ok migration apply, rollback, reapply");
  // Without these, revocation stalls once history is large (found by review with 1.9M rows).
  assert.equal(
    psql("select count(*) from pg_indexes where indexdef like '%.h4\\_%(user_id, id DESC)'"),
    "4",
  );

  psql(`create role ${apiRole} login password '${apiPassword}'; grant h4_authz to ${apiRole}`);
  for (const table of [
    "bhive.h4_providers",
    "recon.h4_location_consents",
    "h4.provider_state",
    "h4.provider_changes",
    "auth.users",
  ])
    denied(apiRole, `select * from ${table}`);
  const lookup = "select h4.provider_visible('BHIVE', 'x')";
  for (const role of ["h4_bhive_runtime", "authenticated", "anon", "bhive_backend"]) {
    denied(role, lookup);
    denied(role, "select * from h4.pending_provider_changes()");
    denied(role, "select h4.ack_provider_changes(array[1]::bigint[])");
  }
  denied("bhive_backend", "select * from recon.h4_providers");
  denied("recon_backend", "select * from bhive.h4_providers");
  denied("bhive_backend", "delete from bhive.h4_location_consents");
  denied("authenticated", "select * from bhive.h4_providers");
  console.log("ok least privilege");

  // Each product's coverage login holds that product's runtime role and nothing else.
  for (const product of PRODUCTS) {
    psql(`create role ${coverageRole(product)} login noinherit password '${coveragePassword}';
          grant h4_${product}_runtime to ${coverageRole(product)}`);
    psql(`insert into h4.geo_markets (product_id, id, name, timezone, enabled)
            values ('${product.toUpperCase()}', 'sfl', 'synthetic', 'UTC', true);
          insert into h4.geo_service_areas (product_id, market_id, area, enabled)
            values ('${product.toUpperCase()}', 'sfl', ST_GeogFromText(
              'SRID=4326;MULTIPOLYGON(((-80.2 26.0,-80.0 26.0,-80.0 26.2,-80.2 26.2,-80.2 26.0)))'), true)`);
    denied(coverageRole(product), "select h4.provider_visible('BHIVE', 'x')");
  }

  execFileSync(
    "openssl",
    [
      ...["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=localhost"],
      ...["-addext", "subjectAltName=IP:127.0.0.1", "-keyout", "key.pem", "-out", "cert.pem"],
    ],
    { cwd: dir, stdio: "ignore" },
  );
  redis = spawn(
    "redis-server",
    ["--port", "0", "--unixsocket", "redis.sock", "--save", "", "--appendonly", "no"],
    { cwd: dir, stdio: "ignore" },
  );
  for (let i = 0; i < 100 && !existsSync(dir + "/redis.sock"); i++) await delay(20);
  const proxyPort = await startProxy();
  const nearbyEnv = Object.fromEntries(
    PRODUCTS.flatMap((product) => [
      [
        `H4_${product.toUpperCase()}_KEY_SHA256`,
        createHash("sha256").update(productKey[product]).digest("hex"),
      ],
      [
        `H4_${product.toUpperCase()}_COVERAGE_DATABASE_URL`,
        `postgres://${coverageRole(product)}:${coveragePassword}@127.0.0.1:${proxyPort}/${db}`,
      ],
    ]),
  );
  let serverLog = "";
  const serverPort = await freePort();
  server = spawn("target/debug/h4-server", [], {
    env: {
      ...nearbyEnv,
      ...process.env,
      H4_ENV: "local",
      H4_ENABLE_LOCAL_INGEST: "1",
      H4_LOCAL_DIR: dir,
      H4_PORT: String(serverPort),
      H4_AUTH_ISSUER: issuer,
      H4_DATABASE_URL: `postgres://${apiRole}:${apiPassword}@127.0.0.1:${proxyPort}/${db}`,
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  server.stderr.on("data", (chunk) => {
    serverLog += chunk;
    process.stderr.write(chunk);
  });
  const [line] = await once(server.stdout, "data", { signal: AbortSignal.timeout(10_000) });
  const origin = line.toString().trim();
  server.stdout.on("data", (chunk) => (serverLog += chunk));
  assert.equal(origin, `https://127.0.0.1:${serverPort}`);

  // A fresh connection each time, so no idle one outlives the certificate or delays shutdown.
  async function health(path) {
    const req = request(origin + path, {
      agent: false,
      ca: readFileSync(dir + "/cert.pem"),
      signal: AbortSignal.timeout(3000),
    });
    req.end();
    const [res] = await once(req, "response");
    let text = "";
    for await (const chunk of res) text += chunk;
    assert.equal(text, "");
    assert.equal(res.headers["cache-control"], "no-store");
    return res.statusCode;
  }
  async function readiness(status, seconds) {
    const until = Date.now() + seconds * 1000;
    while ((await health("/readyz")) !== status) {
      assert.ok(Date.now() < until, `/readyz did not answer ${status} within ${seconds} s`);
      await delay(200);
    }
  }
  assert.equal(await health("/healthz"), 200);
  await readiness(200, 5);
  console.log("ok the server listens on H4_PORT and reports healthy and ready");

  const fix = () => ({
    lat: 26.1224,
    lng: -80.1373,
    observed_at: new Date().toISOString(),
    accuracy_m: 5,
  });
  async function send(token, body, product) {
    const req = request(`${origin}/v1/${product}/locations`, {
      method: "POST",
      ca: readFileSync(dir + "/cert.pem"),
      signal: AbortSignal.timeout(6000),
      headers: { "Content-Type": "application/json", Authorization: "Bearer " + token },
    });
    req.end(JSON.stringify(body));
    const [res] = await once(req, "response");
    if (res.statusCode === 404) return { status: 404 };
    let text = "";
    for await (const chunk of res) text += chunk;
    assert.ok(res.statusCode === 200 || res.statusCode in LOCATION_ERRORS, `status ${res.statusCode}`);
    const data = JSON.parse(text);
    assert.equal(data.request_id, res.headers["x-request-id"]);
    assert.deepEqual(
      Object.keys(data).sort(),
      res.statusCode === 200 ? ["accepted", "request_id"] : ["request_id"],
    );
    if (res.statusCode === 429) assert.equal(res.headers["retry-after"], "2");
    return { status: res.statusCode, accepted: data.accepted };
  }
  // Paced under the local limits: failures refill every two seconds, updates every second.
  async function expect(status, user, body = fix(), product = user.product ?? "bhive") {
    await delay(status === 200 ? 1100 : 2100);
    const result = await send(typeof user === "string" ? user : user.token, body, product);
    assert.equal(result.status, status);
    return result.accepted;
  }

  const driver = await signUp("driver");
  const operator = { ...(await signUp("operator")), product: "recon" };

  const [head, payload] = driver.token.split(".");
  await expect(401, `${head}.${payload}.${"A".repeat(86)}`);
  const shared = [{ alg: "HS256", typ: "JWT" }, JSON.parse(Buffer.from(payload, "base64url"))]
    .map((x) => Buffer.from(JSON.stringify(x)).toString("base64url"))
    .join(".");
  await expect(401, shared + "." + createHmac("sha256", jwtSecret).update(shared).digest("base64url"));
  console.log("ok forged and symmetric-key tokens are rejected");

  await expect(403, driver);
  asBackend("bhive", `insert into bhive.h4_providers (user_id, provider_ref) values ('${driver.id}', 'driver-1')`);
  await expect(403, driver);
  asBackend(
    "bhive",
    `insert into bhive.h4_duty_sessions (user_id, ends_at) values ('${driver.id}', now() + interval '1 hour')`,
  );
  await expect(403, driver);
  consent("bhive", driver, "1 hour");
  const first = fix();
  assert.equal(await expect(200, driver, first), true);
  assert.equal(await expect(200, driver, first), false);
  assert.equal(positionStored("BHIVE", "driver-1"), true);
  assert.equal(positionStored("RECON", "driver-1"), false);
  console.log("ok a signed-in user needs membership, duty and consent");

  await expect(422, driver, { ...fix(), product: "RECON" });
  await expect(413, driver, { padding: "x".repeat(2050) });

  const newest = (table) => `(select max(id) from bhive.${table} where user_id = '${driver.id}')`;
  const cases = [
    ["consent revoked", () => revokeConsent("bhive", driver), () => consent("bhive", driver, "1 hour")],
    [
      "newest of two consents revoked",
      () => {
        consent("bhive", driver, "2 hours");
        asBackend(
          "bhive",
          `update bhive.h4_location_consents set revoked_at = now() where id = ${newest("h4_location_consents")}`,
        );
      },
      () => consent("bhive", driver, "1 hour"),
    ],
    [
      "duty ended",
      () => asBackend("bhive", `update bhive.h4_duty_sessions set ended_at = now() where user_id = '${driver.id}'`),
      () =>
        asBackend(
          "bhive",
          `insert into bhive.h4_duty_sessions (user_id, ends_at) values ('${driver.id}', now() + interval '1 hour')`,
        ),
    ],
    [
      "provider suspended",
      () => asBackend("bhive", `update bhive.h4_providers set status = 'suspended' where user_id = '${driver.id}'`),
      () => asBackend("bhive", `update bhive.h4_providers set status = 'active' where user_id = '${driver.id}'`),
    ],
    [
      "capacity zero",
      () => asBackend("bhive", `update bhive.h4_providers set capacity = 0 where user_id = '${driver.id}'`),
      () => asBackend("bhive", `update bhive.h4_providers set capacity = 2 where user_id = '${driver.id}'`),
    ],
  ];
  for (const [name, revoke, restore] of cases) {
    assert.equal(positionStored("BHIVE", "driver-1"), true, name);
    revoke();
    await positionRemoved("BHIVE", "driver-1");
    await expect(403, driver);
    assert.equal(positionStored("BHIVE", "driver-1"), false, name);
    restore();
    assert.equal(await expect(200, driver), true, name);
    console.log(`ok ${name}: position deleted and next write denied`);
  }

  revokeConsent("bhive", driver);
  consent("bhive", driver, "4 seconds");
  assert.equal(await expect(200, driver), true);
  await delay(3000);
  await expect(403, driver);
  assert.equal(psql("select h4.provider_visible('BHIVE', 'driver-1')"), "f");
  consent("bhive", driver, "1 hour");
  console.log("ok expired consent denies writes and reads");

  assert.equal(await expect(200, driver), true);
  await auth("/logout", {}, driver.token);
  await expect(403, driver);
  assert.equal(psql("select h4.provider_visible('BHIVE', 'driver-1')"), "f");
  await signIn(driver);
  assert.equal(await expect(200, driver), true);
  console.log("ok sign-out denies the still-unexpired token");

  psql(`update auth.users set banned_until = now() + interval '1 hour' where id = '${driver.id}'`);
  await expect(403, driver);
  psql(`update auth.users set banned_until = null where id = '${driver.id}'`);
  console.log("ok banned user is denied");

  grantAll("recon", operator, "op-1");
  assert.equal(await expect(200, operator), true);
  assert.equal(positionStored("RECON", "op-1"), true);
  assert.equal(positionStored("BHIVE", "op-1"), false);
  await expect(403, operator, fix(), "bhive");
  await expect(404, operator, fix(), "unknown");
  console.log("ok a membership in one product grants nothing in the other");

  // One person in both products: each has its own membership, consent, position and visibility.
  const visible = (product, ref) => psql(`select h4.provider_visible('${product}', '${ref}')`);
  grantAll("bhive", operator, "op-1");
  assert.equal(await expect(200, operator, fix(), "bhive"), true);
  assert.equal(await expect(200, operator), true);
  assert.equal(positionStored("BHIVE", "op-1"), true);
  assert.equal(positionStored("RECON", "op-1"), true);
  revokeConsent("bhive", operator);
  await positionRemoved("BHIVE", "op-1");
  assert.equal(positionStored("RECON", "op-1"), true);
  assert.equal(visible("BHIVE", "op-1"), "f");
  assert.equal(visible("RECON", "op-1"), "t");
  await expect(403, operator, fix(), "bhive");
  assert.equal(await expect(200, operator), true);
  consent("bhive", operator, "1 hour");
  assert.equal(await expect(200, operator, fix(), "bhive"), true);
  asBackend("recon", `update recon.h4_providers set status = 'suspended' where user_id = '${operator.id}'`);
  await positionRemoved("RECON", "op-1");
  assert.equal(positionStored("BHIVE", "op-1"), true);
  assert.equal(visible("BHIVE", "op-1"), "t");
  console.log("ok one person in both products is consented and revoked separately");

  // A revocation queued behind a bulk update must still be applied well inside the 60 s expiry.
  assert.equal(await expect(200, driver), true);
  psql(`begin;
        insert into h4.provider_changes (product, provider_ref)
          select 'BHIVE', 'bulk-' || n from generate_series(1, 3000) n;
        update bhive.h4_location_consents set revoked_at = now() where user_id = '${driver.id}';
        notify h4_provider_changed;
        commit;`);
  const queued = Date.now();
  await positionRemoved("BHIVE", "driver-1");
  console.log(`   applied after ${Date.now() - queued} ms`);
  assert.ok(Date.now() - queued < 5000, "a backlog delayed the revocation");
  consent("bhive", driver, "1 hour");
  console.log("ok a revocation behind 3000 queued changes is applied within 5 s");

  assert.equal(await expect(200, driver), true);
  psql(`alter role ${apiRole} nologin;
        select pg_terminate_backend(pid) from pg_stat_activity where usename = '${apiRole}'`);
  await expect(503, driver);
  revokeConsent("bhive", driver);
  assert.equal(positionStored("BHIVE", "driver-1"), true);
  psql(`alter role ${apiRole} login`);
  await delay(7000);
  assert.equal(positionStored("BHIVE", "driver-1"), false, "a revocation made during the outage was lost");
  consent("bhive", driver, "1 hour");
  assert.equal(await expect(200, driver), true);
  console.log("ok database outage fails closed and a revocation made during it is applied");

  databaseSilent = true;
  await expect(503, driver);
  await readiness(503, 15);
  assert.equal(await health("/healthz"), 200);
  databaseSilent = false;
  await readiness(200, 15);
  await delay(5000);
  assert.equal(await expect(200, driver), true);
  revokeConsent("bhive", driver);
  await positionRemoved("BHIVE", "driver-1");
  console.log("ok a silent database times out and the server recovers");

  // The SDK with Node's own fetch, which still verifies the certificate: it only has to know it.
  setDefaultCACertificates([...getCACertificates("default"), readFileSync(dir + "/cert.pem", "utf8")]);
  const sdk = async (token, location = fix(), product = "bhive") => {
    const { requestId, ...result } = await sendLocation({
      baseUrl: origin,
      product,
      token,
      location,
    });
    assert.match(requestId, /^[0-9a-f-]{36}$/);
    return result;
  };
  const refused = (status, error) => ({ ok: false, status, error });
  await delay(2100);
  assert.deepEqual(await sdk(driver.token), refused(403, "forbidden"));
  await delay(2100);
  assert.deepEqual(await sdk("junk"), refused(401, "unauthorized"));
  consent("bhive", driver, "1 hour");
  await delay(1100);
  const sent = fix();
  assert.deepEqual(await sdk(driver.token, sent), { ok: true, accepted: true });
  await delay(1100);
  assert.deepEqual(await sdk(driver.token, sent), { ok: true, accepted: false });
  await delay(1100);
  const stale = { ...fix(), observed_at: new Date(Date.now() - 120_000).toISOString() };
  assert.deepEqual(await sdk(driver.token, stale), refused(422, "invalid_observation"));
  asBackend("recon", `update recon.h4_providers set status = 'active' where user_id = '${operator.id}'`);
  await delay(1100);
  assert.deepEqual(await sdk(operator.token, fix(), "recon"), { ok: true, accepted: true });
  await delay(5100);
  let result;
  let admitted = 0;
  while ((result = await sdk(driver.token)).ok) assert.ok(++admitted <= 10, "never throttled");
  assert.ok(admitted >= 5, `throttled after only ${admitted}`);
  assert.deepEqual(result, { ...refused(429, "throttled"), retryAfterSeconds: 2 });
  console.log("ok SDK: accepted, duplicate, denied, invalid and throttled");

  // Refusals the SDK cannot provoke, so the contract's statuses are checked directly.
  for (const [status, suffix, type] of [
    [400, "?debug=1", "application/json"],
    [415, "", "application/json; charset=utf-8"],
  ]) {
    const response = await fetch(`${origin}/v1/bhive/locations${suffix}`, {
      method: "POST",
      headers: { "Content-Type": type },
      body: "{}",
    });
    assert.equal(response.status, status);
    assert.equal((await response.json()).request_id, response.headers.get("x-request-id"));
    assert.equal(response.headers.get("cache-control"), "no-store");
  }
  console.log("ok query strings and other content types are refused");

  // The bare JSON array form, which serde alone would accept, is refused.
  await delay(5100);
  consent("bhive", driver, "1 hour");
  await expect(200, driver);
  const array = fix();
  await expect(422, driver, [array.lat, array.lng, array.accuracy_m, new Date().toISOString()]);
  console.log("ok a location sent as a bare array is refused");

  // --- Who is nearby ---
  await delay(2100);
  asBackend("recon", `update recon.h4_providers set status = 'active' where user_id = '${operator.id}'`);
  const far = await signUp("far");
  grantAll("bhive", far, "far-1");
  assert.equal(await expect(200, far, { ...fix(), lat: 26.14 }), true);
  assert.equal(await expect(200, driver), true);
  assert.equal(await expect(200, operator, fix(), "recon"), true);
  assert.equal(await expect(200, operator, { ...fix(), lat: 26.1225 }, "bhive"), true);
  // Providers reporting at the same moment all get through.
  await delay(1100);
  await Promise.all([
    expect(200, far, { ...fix(), lat: 26.14 }),
    expect(200, driver),
    expect(200, operator, fix(), "recon"),
    expect(200, operator, { ...fix(), lat: 26.1225 }, "bhive"),
  ]);

  const here = { lat: 26.1224, lng: -80.1373, radius_m: 5000 };
  async function raw(path, credential, body, headers = {}) {
    const response = await fetch(origin + path, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        ...(credential && { Authorization: "Bearer " + credential }),
        ...headers,
      },
      body: typeof body === "string" ? body : JSON.stringify(body),
      signal: AbortSignal.timeout(8000),
    });
    const data = await response.json();
    assert.equal(data.request_id, response.headers.get("x-request-id"));
    assert.equal(response.headers.get("cache-control"), "no-store");
    if (response.status !== 200) {
      assert.ok(response.status in NEARBY_ERRORS || response.status in LOCATION_ERRORS);
      assert.deepEqual(Object.keys(data), ["request_id"]);
    }
    return { status: response.status, data };
  }
  const path = (product) => `/v1/${product}/providers/nearby`;
  const ask = async (query = here, product = "bhive") => {
    const { requestId, ...result } = await findNearbyProviders({
      baseUrl: origin,
      product,
      key: productKey[product],
      query,
    });
    assert.match(requestId, /^[0-9a-f-]{36}$/);
    return result;
  };
  const found = (providers, truncated = false) => ({
    ok: true,
    outcome: "found",
    providers,
    truncated,
  });
  endWarmUp(); // A quick run would still be inside the first window.
  assert.deepEqual(await ask(), found(["driver-1", "op-1", "far-1"]));
  assert.deepEqual(await ask({ ...here, limit: 2 }), found(["driver-1", "op-1"], true));
  assert.deepEqual(await ask({ ...here, radius_m: 500 }), found(["driver-1", "op-1"]));
  assert.deepEqual(await ask(here, "recon"), found(["op-1"]));
  assert.deepEqual(await ask({ ...here, lat: 26.19, radius_m: 100 }), found([]));
  assert.deepEqual(await ask({ ...here, lat: 27 }), { ok: true, outcome: "outside_coverage" });
  const { data } = await raw(path("bhive"), productKey.bhive, here);
  assert.deepEqual(Object.keys(data).sort(), ["outcome", "providers", "request_id", "truncated"]);
  console.log("ok nearby: ranked, limited, per product, no positions; outside coverage is distinct");

  await delay(5000);
  for (const [status, credential, product] of [
    [401, productKey.recon, "bhive"],
    [401, productKey.bhive, "recon"],
    [401, driver.token, "bhive"],
  ]) {
    await delay(2100);
    assert.equal((await raw(path(product), credential, here)).status, status);
  }
  await delay(2100);
  await expect(401, productKey.bhive, fix(), "bhive");
  console.log("ok a key works only for its product; user tokens and keys are not interchangeable");

  await delay(5000);
  for (const body of [
    { ...here, product: "RECON" },
    { ...here, radius_m: 50_001 },
    { ...here, radius_m: 0 },
    { ...here, limit: 0 },
    { ...here, limit: 501 },
    { ...here, lat: 91 },
    [here.lat, here.lng, here.radius_m],
  ])
    assert.equal((await raw(path("bhive"), productKey.bhive, body)).status, 422, JSON.stringify(body));
  await delay(5000);
  assert.equal((await raw(path("bhive") + "?a=1", productKey.bhive, here)).status, 400);
  assert.equal(
    (await raw(path("bhive"), productKey.bhive, here, { "Content-Type": "text/plain" })).status,
    415,
  );
  assert.equal((await raw(path("bhive"), productKey.bhive, "x".repeat(2050))).status, 413);
  console.log("ok nearby: invalid requests are refused");

  // Sign-out leaves the position stored, so only the visibility check can hide it.
  await delay(5000);
  await auth("/logout", {}, far.token);
  assert.equal(positionStored("BHIVE", "far-1"), true);
  assert.deepEqual(await ask(), found(["driver-1", "op-1"]));
  console.log("ok a signed-out provider is hidden while the position is still stored");

  assert.equal(await expect(200, driver), true);
  revokeConsent("bhive", driver);
  assert.deepEqual(await ask(), found(["op-1"]));
  await positionRemoved("BHIVE", "driver-1");
  asBackend("bhive", `update bhive.h4_duty_sessions set ended_at = now() where user_id = '${operator.id}'`);
  assert.deepEqual(await ask(), found([]));
  assert.deepEqual(await ask(here, "recon"), found(["op-1"]));
  console.log("ok revoked consent and ended duty remove a provider from the results");

  await delay(3000);
  psql(`revoke h4_bhive_runtime from ${coverageRole("bhive")};
        select pg_terminate_backend(pid) from pg_stat_activity where usename = '${coverageRole("bhive")}'`);
  assert.deepEqual(await ask(), { ok: false, status: 503, error: "unavailable" });
  psql(`grant h4_bhive_runtime to ${coverageRole("bhive")}`);
  psql(`revoke execute on function h4.provider_visible(text, text) from h4_authz`);
  assert.equal(await expect(200, operator, fix(), "recon"), true);
  assert.deepEqual(await ask(here, "recon"), { ok: false, status: 503, error: "unavailable" });
  psql(`grant execute on function h4.provider_visible(text, text) to h4_authz`);
  assert.deepEqual(await ask(here, "recon"), found(["op-1"]));
  console.log("ok unknown coverage or authorization is unavailable, not an empty list");

  let last;
  let searches = 0;
  while ((last = await ask()).ok) assert.ok(++searches <= 20, "never throttled");
  assert.deepEqual(last, { ok: false, status: 429, error: "throttled", retryAfterSeconds: 2 });
  console.log("ok nearby searches are rate limited");

  for (const secret of [...Object.values(productKey), driver.token, "26.1224", "-80.1373"])
    assert.ok(!serverLog.includes(secret), "the server log holds a secret or a position");
  console.log("ok the server log holds no key, token or coordinate");

  const exited = (child) => once(child, "exit", { signal: AbortSignal.timeout(15_000) });
  const redisDown = exited(redis);
  redis.kill();
  await redisDown;
  await readiness(503, 15);
  rmSync(dir + "/redis.sock", { force: true });
  redis = spawn(
    "redis-server",
    ["--port", "0", "--unixsocket", "redis.sock", "--save", "", "--appendonly", "no"],
    { cwd: dir, stdio: "ignore" },
  );
  await readiness(200, 15);
  await delay(5000);
  assert.equal(await expect(200, operator, fix(), "recon"), true);
  assert.deepEqual(await ask(here, "recon"), { ok: false, status: 503, error: "unavailable" });
  endWarmUp();
  assert.deepEqual(await ask(here, "recon"), found(["op-1"]));
  console.log("ok a Redis restart is unready while it lasts and needs no server restart");

  // Updates cannot be authorized, although Redis and the rest of the database work.
  const membershipLookup = "function h4.session_memberships(text, uuid, uuid)";
  psql(`revoke execute on ${membershipLookup} from h4_authz`);
  await readiness(503, 15);
  await delay(31_000);
  psql(`grant execute on ${membershipLookup} to h4_authz`);
  await readiness(200, 15);
  await delay(3000);
  assert.deepEqual(await ask(here, "recon"), { ok: false, status: 503, error: "unavailable" });
  endWarmUp();
  assert.equal(await expect(200, operator, fix(), "recon"), true);
  assert.deepEqual(await ask(here, "recon"), found(["op-1"]));
  console.log("ok an authorization outage warms search up again instead of answering empty");

  const burst = [];
  for (let i = 0; i < 5; i++) burst.push((await send("junk", fix(), "bhive")).status);
  assert.ok(burst.includes(429), "failed authentication is not throttled");
  const stopped = exited(server);
  server.kill("SIGTERM");
  assert.deepEqual(await stopped, [0, null]);
  await assert.rejects(health("/healthz"));
  console.log("ok SIGTERM stops the server cleanly");

  await hosted(nearbyEnv, proxyPort);
  console.log("HTTPS ingestion with Supabase Auth passed");
} finally {
  hostedIssuer?.close();
  hostedIssuer?.closeAllConnections();
  for (const child of [server, redis, hostedRedis])
    if (child?.pid && child.exitCode === null && child.signalCode === null) {
      const done = once(child, "exit");
      child.kill();
      await done;
    }
  const attempt = (action) => {
    try {
      action();
    } catch (error) {
      console.error("cleanup failed:", error.message.split("\n")[0]);
    }
  };
  attempt(() => execFileSync("docker", ["rm", "-f", authContainer], { stdio: "ignore" }));
  attempt(resetPgTls);
  // Ending the session releases the lock.
  tlsLock?.stdin.end();
  attempt(() => psql(`drop database if exists ${db} with (force)`, "postgres"));
  attempt(() => psql(`drop role if exists ${apiRole}`, "postgres"));
  attempt(() => psql(`drop role if exists ${authRole}`, "postgres"));
  for (const product of PRODUCTS)
    attempt(() => psql(`drop role if exists ${coverageRole(product)}`, "postgres"));
  proxy?.close();
  for (const socket of sockets) socket.destroy();
  rmSync(dir, { recursive: true, force: true });
}
