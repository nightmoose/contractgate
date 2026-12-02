"""Contract search client methods."""

from __future__ import annotations

import httpx
import pytest

from contractgate import Client
from contractgate.exceptions import HTTPError


def test_search_related_plan_limit_402():
    def handler(request: httpx.Request) -> httpx.Response:
        return httpx.Response(
            402,
            json={
                "error": "plan_limit",
                "code": "plan_limit",
                "resource": "contract_search",
                "message": "upgrade",
            },
        )

    client = Client(base_url="https://gw", api_key="k", transport=httpx.MockTransport(handler))
    with pytest.raises(HTTPError) as ei:
        client.search_related(contract_id="aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa")
    assert ei.value.status == 402
    client.close()


def test_search_related_query():
    seen: dict = {}

    def handler(request: httpx.Request) -> httpx.Response:
        seen["path"] = request.url.path
        seen["params"] = dict(request.url.params)
        return httpx.Response(200, json={"contract_id": "c", "results": []})

    client = Client(
        base_url="https://gw",
        api_key="k",
        transport=httpx.MockTransport(handler),
    )
    out = client.search_related(contract_id="aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa", limit=5)
    assert out["results"] == []
    assert seen["path"] == "/contracts/search/related"
    assert seen["params"]["contract_id"] == "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
    assert seen["params"]["limit"] == "5"
    client.close()


def test_search_suggest_posts_samples():
    import json

    def handler(request: httpx.Request) -> httpx.Response:
        payload = json.loads(request.content.decode())
        assert payload["samples"][0]["x"] == 1
        return httpx.Response(200, json={"nearest": [], "yaml_sketch": "n: x", "field_count": 1, "sample_count": 1})

    client = Client(base_url="https://gw", api_key="k", transport=httpx.MockTransport(handler))
    out = client.search_suggest(samples=[{"x": 1}], name="evt")
    assert "yaml_sketch" in out
    client.close()