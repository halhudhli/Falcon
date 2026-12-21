#!/usr/bin/env python3
"""Live Nuvio auth gate (no owner account): official backend +
publishable key answer, password grant rejects bad credentials
with the documented shape, addons table refuses anon reads.
Mirrors NuvioMobile AuthRepository/AddonRepository endpoints."""
import json, time, urllib.request, urllib.error
BACKEND="https://api.nuvio.tv"
KEY="sb_publishable_1Clq8rlTVACkdcZuqr6_AD__xUUC_EN"
def call(method,url,body=None,auth=None):
    req=urllib.request.Request(url,method=method,
        data=json.dumps(body).encode() if body else None)
    req.add_header("apikey",KEY)
    req.add_header("Authorization",f"Bearer {auth or KEY}")
    if body: req.add_header("Content-Type","application/json")
    req.add_header("User-Agent","Falcon/2.0 (auth gate)")
    for attempt in range(4):
        try:
            with urllib.request.urlopen(req,timeout=30) as r:
                return r.status,json.loads(r.read().decode() or "{}")
        except urllib.error.HTTPError as e:
            return e.code,json.loads(e.read().decode() or "{}")
        except Exception:
            if attempt == 3: raise
            time.sleep(5 * (attempt + 1))
s,v=call("GET",f"{BACKEND}/auth/v1/health")
assert s==200 and v.get("name")=="GoTrue", (s,v)
s,v=call("POST",f"{BACKEND}/auth/v1/token?grant_type=password",
         {"email":"nobody@example.invalid","password":"wrong-probe"})
assert s==400 and v.get("error_code")=="invalid_credentials", (s,v)
s,v=call("GET",f"{BACKEND}/rest/v1/addons?select=url&profile_id=eq.1&order=sort_order.asc")
assert s in (401,403), (s,v)  # RLS: anon cannot read account addons
s,v=call("GET",f"{BACKEND}/auth/v1/user")
assert s in (401,403), (s,v)
print("NUVIO_AUTH_GATE_OK health+password-grant+rls+user-validate")
