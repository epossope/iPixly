"""One-shot native private-channel input for the disabled real provider child."""
from worker_ipc import Channel,Grant,ConnectGrant,Type,Prompt,parse_login,parse_code,ProtocolError
from offline_lab import Refused
LIVE_NATIVE_INPUT_ENABLED=False
class NativeCancel(Refused):pass

class NativePromptReader:
    """Exactly one login pair, at most one required trusted-device code.

    Only expected private pipe frame is consumed. No generic callback,
    environment, clipboard, browser or UI-renderer input. Password stored
    briefly only between account/password callbacks, then dropped; Python
    immutable copies cannot be guaranteed zeroized.
    """
    def __init__(self,channel,grant):
        if type(channel) is not Channel or channel._parent is not False or type(grant) not in (Grant,ConnectGrant):
            raise Refused("native input scope")
        grant.validate()
        self._channel=channel;self._grant=grant;self._state="account";self._password=None
    def bound_to(self,grant):
        return type(grant) is type(self._grant) and grant==self._grant
    def _receive(self,expected):
        kind,raw=self._channel.receive()
        if kind is Type.CANCEL:
            self.close();raise NativeCancel("owner cancelled")
        if kind is not expected:
            self.close();raise Refused("unexpected native prompt frame")
        return raw
    def read(self,_prompt,limit,_report=lambda _:None):
        if not LIVE_NATIVE_INPUT_ENABLED:raise Refused("native input disabled")
        if self._state=="account" and limit==254:
            self._channel.send(Type.PROMPT,bytes((Prompt.LOGIN,)))
            raw=self._receive(Type.LOGIN_SECRET)
            account,password=parse_login(raw);del raw
            # Preserve existing stricter provider limits, never truncate.
            if len(account.encode("utf-16-le"))//2>254 or len(password.encode("utf-16-le"))//2>256:
                del account,password;self.close();raise Refused("native login length")
            self._password=password;del password;self._state="password"
            return account
        if self._state=="password" and limit==256:
            value=self._password;self._password=None;self._state="code_or_done"
            if value is None:self.close();raise Refused("native password missing")
            return value
        if self._state=="code_or_done" and limit==6:
            self._state="done";self._channel.send(Type.PROMPT,bytes((Prompt.CODE,)))
            raw=self._receive(Type.CODE_SECRET);code=parse_code(raw);del raw
            return code
        self.close();raise Refused("native prompt not approved")
    def close(self):
        self._password=None;self._state="closed"