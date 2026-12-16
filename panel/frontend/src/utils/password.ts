const DEFAULT_CHARSET =
  "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*()-_=+";

/**
 * Generates a cryptographically strong random password using Web Crypto (`crypto.getRandomValues`)
 * with rejection sampling to avoid modulo bias. Never uses `Math.random()`.
 */
export function generateStrongPassword(length = 16, charset = DEFAULT_CHARSET): string {
  if (length <= 0 || charset.length === 0) return "";
  const cryptoObj = globalThis.crypto;
  if (!cryptoObj || typeof cryptoObj.getRandomValues !== "function") {
    throw new Error("Secure random generator (crypto.getRandomValues) is unavailable");
  }

  const maxUnbiased = Math.floor(256 / charset.length) * charset.length;
  const chars: string[] = [];
  const buf = new Uint8Array(Math.max(32, length * 2));

  while (chars.length < length) {
    cryptoObj.getRandomValues(buf);
    for (let i = 0; i < buf.length && chars.length < length; i++) {
      const byte = buf[i];
      if (byte < maxUnbiased) {
        chars.push(charset.charAt(byte % charset.length));
      }
    }
  }
  return chars.join("");
}
