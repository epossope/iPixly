"""Generate reviewed MIT upstream memory-only patch without importing upstream.
Exact upstream hash pinned; no network/process actions. This is not a live launcher.
"""
from pathlib import Path
import ast
import hashlib
import zipfile

SOURCE_SHA = "2aedf3bd1957fbfc4363339263f2a2502796f89ebda02772300b52a0fe894bc4"
FILES = ("pyicloud_ipd/base.py", "pyicloud_ipd/session.py", "icloudpd/authentication.py")


def once(text, before, after):
    if text.count(before) != 1:
        raise ValueError("unexpected upstream anchor")
    return text.replace(before, after, 1)


def wrap_range(text, first, end, header, alternative):
    if text.count(first) != 1 or text.count(end) != 1:
        raise ValueError("unexpected upstream range")
    a = text.index(first)
    b = text.index(end, a)
    body = text[a:b]
    return text[:a] + header + "".join("    " + line if line.strip() else line
        for line in body.splitlines(keepends=True)) + alternative + text[b:]


def patched_sources(wheel: Path):
    if hashlib.sha256(wheel.read_bytes()).hexdigest() != SOURCE_SHA:
        raise ValueError("wrong source artifact")
    with zipfile.ZipFile(wheel) as z:
        raw = {n: z.read(n).decode("utf8") for n in FILES}
    base = raw[FILES[0]]
    base = once(base, "        ignore_indexing_state: bool = False,\n    ):\n",
        "        ignore_indexing_state: bool = False,\n        memory_only: bool = False,\n    ):\n"
        "        if memory_only and (cookie_directory is not None or verify is not True "
        "or response_observer is not None or logging.root.manager.disable <= logging.CRITICAL):\n"
        "            raise ValueError('memory-only mode requires isolated quiet verified TLS')\n"
        "        self.memory_only = memory_only\n")
    base = wrap_range(base, "        if cookie_directory:\n",
        "        session_client_id: str | None",
        "        if not self.memory_only:\n",
        "        else:\n            self.session_data = {}\n")
    # requests.Session already initializes its in-memory RequestsCookieJar.
    base = wrap_range(base, "        cookiejar_path = self.cookiejar_path\n",
        "        # Unsure if this is still needed\n",
        "        if not self.memory_only:\n", "")
    for kind in ("cookiejar", "session"):
        line = f'        """Get path for {"cookiejar" if kind == "cookiejar" else "session data"} file."""\n'
        base = once(base, line, line +
            "        if self.memory_only:\n            raise RuntimeError('persistent session forbidden')\n")
    base = once(base, "        self.session.verify = verify\n",
        "        self.session.verify = verify\n"
        "        if self.memory_only:\n            self.session.trust_env = False\n")
    session = once(raw[FILES[1]], "        # Charge logging to the right service endpoint\n",
        "        if self.service.memory_only and (kwargs.get('verify', True) is not True "
        "or self.verify is not True or self.trust_env or self.response_observer is not None "
        "or logging.root.manager.disable <= logging.CRITICAL):\n"
        "            raise RuntimeError('memory-only transport policy refused')\n"
        "        read_policy = getattr(self.service, 'read_only_policy', None)\n"
        "        read_grant = read_policy.authorize(method, url, kwargs) if read_policy is not None else None\n"
        "        # Charge logging to the right service endpoint\n")
    session = once(session, '        content_type = response.headers.get("Content-Type", "").split(";")[0]\n',
        "        if read_grant is not None:\n            response = read_policy.bound_response(read_grant, response)\n"
        '        content_type = response.headers.get("Content-Type", "").split(";")[0]\n')
    session = wrap_range(session, "        # Save session_data to file\n",
        "        if not response.ok and (\n",
        "        if not self.service.memory_only:\n", "")
    auth = raw[FILES[2]]
    auth = once(auth, "    mfa_auto_push: bool = True,\n) -> PyiCloudService:\n",
        "    mfa_auto_push: bool = True,\n    memory_only: bool = False,\n) -> PyiCloudService:\n")
    auth = once(auth, '    logger.debug("Authenticating...")\n',
        "    if memory_only and (set(password_providers) != {'console'} or mfa_provider != MFAProvider.CONSOLE "
        "or cookie_directory is not None or response_observer is not None):\n"
        "        raise ValueError('memory-only login requires local console')\n"
        '    logger.debug("Authenticating...")\n')
    auth = once(auth, "            ignore_indexing_state=ignore_indexing_state,\n",
        "            ignore_indexing_state=ignore_indexing_state,\n            memory_only=memory_only,\n")
    auth = once(auth, "    if valid_password:\n        # save valid password to all providers\n",
        "    if valid_password and not memory_only:\n        # save valid password to all providers\n")
    patched = dict(zip(FILES, (base, session, auth)))
    for text in patched.values():
        ast.parse(text)
    return raw, patched
