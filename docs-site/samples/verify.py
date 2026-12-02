import hashlib
import hmac


def verify(secrets, header, body, now_seconds, tolerance_seconds=300):
    if isinstance(secrets, str):
        secrets = [secrets]
    timestamp = None
    signatures = []
    for part in header.split(","):
        key, _, value = part.strip().partition("=")
        if key == "t" and value.isdigit():
            timestamp = int(value)
        elif key == "v1":
            try:
                signatures.append(bytes.fromhex(value))
            except ValueError:
                pass
    if timestamp is None or not signatures:
        return False
    if abs(now_seconds - timestamp) > tolerance_seconds:
        return False
    signed = f"{timestamp}.{body}".encode()
    for secret in secrets:
        expected = hmac.new(secret.encode(), signed, hashlib.sha256).digest()
        if any(hmac.compare_digest(given, expected) for given in signatures):
            return True
    return False
