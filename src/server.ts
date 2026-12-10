// Local start with Bun: bun src/server.ts (port from PORT, default 8788; settings from the environment).
import worker, { type Env } from "./index";

const port = Number(process.env.PORT) || 8788;
const env = process.env as Env;
console.log(`MuzicStream lyrics source on http://localhost:${port}`);

export default { port, fetch: (req: Request) => worker.fetch(req, env) };
