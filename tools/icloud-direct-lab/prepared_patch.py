"""Additional isolated prepared-send patch; no production launch."""
import ast
from memory_patch import patched_sources,once

def prepared_sources(wheel):
    raw,p=patched_sources(wheel)
    n="pyicloud_ipd/base.py"
    p[n]=once(p[n],"        memory_only: bool = False,\n    ):\n",
        "        memory_only: bool = False,\n        prepared_gate=None,\n    ):\n"
        "        if memory_only and prepared_gate is None:\n"
        "            raise ValueError('prepared transport gate required')\n"
        "        self.prepared_gate = prepared_gate\n")
    # The upstream password filter holds the actual password in Filter.name
    # and attaches it to global loggers. Memory-only already requires
    # logging disabled; never construct or attach that filter in this mode.
    p[n]=once(p[n],"            # set logging filter\n"
        "            self.password_filter = PyiCloudPasswordFilter(password)\n"
        "            LOGGER.addFilter(self.password_filter)\n",
        "            if not self.memory_only:\n"
        "                # set logging filter\n"
        "                self.password_filter = PyiCloudPasswordFilter(password)\n"
        "                LOGGER.addFilter(self.password_filter)\n")
    n="icloudpd/authentication.py"
    p[n]=once(p[n],"    memory_only: bool = False,\n) -> PyiCloudService:\n",
        "    memory_only: bool = False,\n    prepared_gate=None,\n) -> PyiCloudService:\n")
    p[n]=once(p[n],"            memory_only=memory_only,\n",
        "            memory_only=memory_only,\n            prepared_gate=prepared_gate,\n")
    n="pyicloud_ipd/session.py"
    p[n]=once(p[n],"    def observe(self, response: Response) -> Response:\n",
        "    def send(self, request, **kwargs):\n"
        "        if not self.service.memory_only:\n"
        "            return super().send(request, **kwargs)\n"
        "        gate = self.service.prepared_gate\n"
        "        if gate is None or self.verify is not True or self.trust_env or "
        "self.response_observer is not None or logging.root.manager.disable <= logging.CRITICAL:\n"
        "            raise RuntimeError('prepared transport gate refused')\n"
        "        kwargs = gate.authorize_prepared(request, kwargs)\n"
        "        return gate.bound(super().send(request, **kwargs))\n\n"
        "    def observe(self, response: Response) -> Response:\n")
    for t in p.values():ast.parse(t)
    return raw,p
