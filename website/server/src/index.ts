import express, { Request, Response, NextFunction } from 'express';
import helmet from 'helmet';
import cors from 'cors';
import dotenv from 'dotenv';

dotenv.config();

const app = express();
app.disable('x-powered-by');
app.set('trust proxy', 1);

const parsedPort = Number.parseInt(process.env.PORT || '3061', 10);
if (!Number.isInteger(parsedPort) || parsedPort < 1 || parsedPort > 65535) {
  throw new Error(`Invalid PORT value: ${process.env.PORT}`);
}
const PORT = parsedPort;

const allowedOrigins = (
  process.env.CORS_ORIGIN || 'http://127.0.0.1:3060,http://localhost:3060'
)
  .split(',')
  .map((o) => o.trim())
  .filter(Boolean);

app.use(helmet());
app.use(
  cors({
    origin(origin, callback) {
      // Allow non-browser / same-origin requests without an Origin header.
      if (!origin || allowedOrigins.includes(origin)) {
        callback(null, true);
      } else {
        callback(null, false);
      }
    },
    methods: ['GET', 'HEAD', 'OPTIONS'],
  })
);
app.use(express.json({ limit: '16kb' }));

// Lightweight fixed-window per-IP rate limiter (120 requests / 60s)
const RATE_WINDOW_MS = 60_000;
const RATE_MAX_REQUESTS = 120;
const rateBuckets = new Map<string, { count: number; resetAt: number }>();

const cleanupTimer = setInterval(() => {
  const now = Date.now();
  for (const [ip, bucket] of rateBuckets.entries()) {
    if (bucket.resetAt <= now) {
      rateBuckets.delete(ip);
    }
  }
}, RATE_WINDOW_MS);
cleanupTimer.unref();

app.use((req: Request, res: Response, next: NextFunction) => {
  const key = req.ip || req.socket.remoteAddress || 'unknown';
  const now = Date.now();
  let bucket = rateBuckets.get(key);
  if (!bucket || bucket.resetAt <= now) {
    bucket = { count: 1, resetAt: now + RATE_WINDOW_MS };
    rateBuckets.set(key, bucket);
  } else {
    bucket.count += 1;
  }
  if (bucket.count > RATE_MAX_REQUESTS) {
    res.setHeader('Retry-After', String(Math.ceil((bucket.resetAt - now) / 1000)));
    res.status(429).json({ error: 'Too many requests' });
    return;
  }
  next();
});

// Health check
app.get('/api/health', (_req, res) => {
  res.json({ status: 'ok', timestamp: new Date().toISOString() });
});

// Pricing — DockPanel is free and open source
app.get('/api/pricing', (_req, res) => {
  res.json({
    plan: 'free',
    price: 0,
    features: ['Unlimited servers', 'All features', 'Community support'],
  });
});

// Centralized JSON error handler (prevents leaking stack traces)
app.use((err: Error & { status?: number; type?: string }, _req: Request, res: Response, _next: NextFunction) => {
  const status = err.status && err.status >= 400 && err.status < 600 ? err.status : 500;
  const message =
    err.type === 'entity.too.large'
      ? 'Request payload too large'
      : status < 500
      ? err.message || 'Bad request'
      : 'Internal server error';
  res.status(status).json({ error: message });
});

const server = app.listen(PORT, '0.0.0.0', () => {
  console.log(`DockPanel API running on port ${PORT}`);
});

function shutdown(signal: string) {
  console.log(`Received ${signal}, shutting down DockPanel website API...`);
  clearInterval(cleanupTimer);
  server.close(() => {
    process.exit(0);
  });
  setTimeout(() => process.exit(1), 10_000).unref();
}

process.on('SIGTERM', () => shutdown('SIGTERM'));
process.on('SIGINT', () => shutdown('SIGINT'));
