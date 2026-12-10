// Local start with Bun: bun src/server.ts, or the compiled executable from a release.
// Port from PORT (default 8788), address from HOST (default all interfaces); settings from the environment.
import worker, { type Env } from "./index";

const port = Number(process.env.PORT) || 8788;
const hostname = process.env.HOST || "0.0.0.0";
const env = process.env as Env;
Bun.serve({ port, hostname, fetch: (req: Request) => worker.fetch(req, env) });
console.log(`MuzicStream lyrics source on http://${hostname}:${port}`);
