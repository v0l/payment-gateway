const crypto = require("node:crypto");

function verify(secrets, header, body, nowSeconds, toleranceSeconds = 300) {
  const list = Array.isArray(secrets) ? secrets : [secrets];
  let timestamp = NaN;
  const signatures = [];
  for (const part of header.split(",")) {
    const [key, value] = part.trim().split("=");
    if (key === "t") timestamp = Number(value);
    if (key === "v1" && value) signatures.push(Buffer.from(value, "hex"));
  }
  if (!Number.isFinite(timestamp) || signatures.length === 0) return false;
  if (Math.abs(nowSeconds - timestamp) > toleranceSeconds) return false;
  return list.some((secret) => {
    const expected = crypto.createHmac("sha256", secret).update(`${timestamp}.${body}`).digest();
    return signatures.some((given) => given.length === expected.length && crypto.timingSafeEqual(given, expected));
  });
}

module.exports = { verify };
