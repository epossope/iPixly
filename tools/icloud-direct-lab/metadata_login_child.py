"""Declared future direct-account flow, not a launchable program.
No actual login until separate native harness acceptance and source gate.
"""
import logging,re
from offline_lab import Refused
from metadata_probe import LIVE_METADATA_ENABLED,primary_count_plan,fetch_count
from prepared_gate import PreparedGate
from owner_console import local_secret

def _require_explicit_new_signin():
    raise Refused("new explicit owner sign-in required")

def owner_authenticated(action,report=lambda _:None):
    # Legacy isolated console path unchanged unless explicitly selected.
    return _owner_authenticated(action,report,local_secret)

def owner_authenticated_native(action,report,native_input):
    from worker_native_input import NativePromptReader,LIVE_NATIVE_INPUT_ENABLED
    if not LIVE_NATIVE_INPUT_ENABLED or type(native_input) is not NativePromptReader:
        raise Refused("native owner input disabled")
    try:return _owner_authenticated(action,report,native_input.read,native_input=native_input)
    finally:native_input.close()

def _owner_authenticated(action,report,secret_reader,*,native_input=None):
    report("disabled")
    if not LIVE_METADATA_ENABLED:
        raise Refused("metadata-only live account flow disabled")
    # Owner entry is only inside demonstrated AppContainer and visible console.
    report("child_token")
    from inert_container_child import token_is_container
    if not token_is_container():raise Refused("isolated token required")
    logging.disable(100)
    report("dependency_import")
    from pyicloud_ipd.base import PyiCloudService
    report("account_input")
    account=secret_reader("Введите email Apple Account, НЕ номер телефона. Текст скрыт: введите email и нажмите Enter.",254,lambda stage:report("account_console_"+stage))
    report("account_shape")
    if not re.fullmatch(r"[A-Za-z0-9._+%'-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}",account):
        raise Refused("invalid account identifier")
    asked=False
    def password_provider():
        nonlocal asked
        if asked:raise Refused("repeat authentication refused")
        asked=True
        report("password_input")
        value=secret_reader("Введите пароль Apple Account. Ввод скрыт. Нажмите Enter и дождитесь следующего сообщения.",256,lambda stage:report("password_console_"+stage))
        report("authentication")
        return value
    gate=PreparedGate(adp=False)
    service=None
    try:
        # Normal pinned upstream SRP; no alternative provider, no raw login,
        # no stored/reused session, no bypass, no family data retrieval.
        report("authentication")
        service=PyiCloudService("com",account,password_provider,verify=True,
            with_family=False,memory_only=True,prepared_gate=gate)
        del account
        report("verification")
        if service.requires_2sa and not service.requires_2fa:
            raise Refused("unsupported two-step flow")
        if service.requires_2fa:
            # First trial only ordinary trusted-device code; no fallback, resend,
            # enumeration of phone numbers or FIDO handling in this UI.
            if not service.trigger_push_notification():
                raise Refused("trusted-device prompt unavailable")
            report("code_input")
            code=secret_reader("Введите 6-значный код с доверенного устройства Apple. Ввод скрыт. Нажмите Enter.",6,lambda stage:report("code_console_"+stage))
            try:
                report("verification")
                if not re.fullmatch(r"[0-9]{6}",code) or not service.validate_2fa_code(code):
                    raise Refused("verification refused")
            finally:
                del code
        if service.requires_2fa or service.requires_2sa:
            raise Refused("verification not complete")
        # Never retain a callable capable of a second password input after
        # successful authentication. No password filter may exist in memory mode.
        if service.password_filter is not None:
            raise Refused("unexpected password filter")
        service.password_provider=_require_explicit_new_signin
        if native_input is not None:native_input.close()
        result=action(service,gate,report)
        report("child_cleanup")
        return result
    finally:
        if service is not None:
            service.session.cookies.clear()
            service.session_data.clear()
            service.session.close()

def owner_count_only(report=lambda _:None):
    def count(service,gate,report):
        report("count_plan")
        root=service._get_webservice_url("ckdatabasews")
        plan=primary_count_plan(root,service.params,authenticated_dsid=service.data["dsInfo"]["dsid"])
        report("count_request")
        return fetch_count(service.session,gate,plan)
    return owner_authenticated(count,report)