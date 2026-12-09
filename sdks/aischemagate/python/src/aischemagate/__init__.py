"""AISchemaGate — alias over ``contractgate`` for LLM output validation.

The root import re-exports the ``contractgate`` public surface and
``contractgate.llm`` so ``from aischemagate import LLMGate`` works for
AISchemaGate users. Framework adapters live in optional submodules
(``aischemagate.langchain``, ``aischemagate.llamaindex``,
``aischemagate.instructor``) and are not imported here.

Both brands share the same backend, tenant service, and API keys. The
``api_key`` is the same ``cg_live_...`` the dashboard issues.
"""

from contractgate import (
    AsyncClient,
    AuditEntry,
    AuthError,
    BadRequestError,
    BatchIngestResponse,
    Client,
    CompiledContract,
    ConflictError,
    ConnectionError,
    Contract,
    ContractCompileError,
    ContractGateError,
    ContractResponse,
    EgressOutcome,
    EgressResponse,
    FieldDefinition,
    FieldType,
    HTTPError,
    IngestEventResult,
    IngestionStats,
    MaskStyle,
    MetricDefinition,
    MetricType,
    NotFoundError,
    PlanRequiredError,
    ServerError,
    Transform,
    TransformKind,
    ValidationFailedError,
    ValidationResult,
    VersionResponse,
    VersionSummary,
    Violation,
    ViolationKind,
    __version__ as _contractgate_version,
)
from contractgate.llm import (
    MAX_RETRIES_CAP,
    AsyncLLMGate,
    LLMGate,
    LLMGateResult,
    LLMResponseError,
    extract_json,
)

# Older published contractgate builds do not export these yet. Keep the
# package importable and surface them only when that release is installed.
_streaming_exports = []
try:
    from contractgate.llm import CompletedField, StreamPart, StreamingOptions
except ImportError:
    pass
else:
    _streaming_exports = ["StreamPart", "CompletedField", "StreamingOptions"]

from aischemagate.route_check import (
    RouteCheckResult,
    RouteRecorder,
    route_check,
    run_route_check,
)

__version__ = "0.5.0"
__contractgate_version__ = _contractgate_version

__all__ = [
    "__version__",
    "__contractgate_version__",
    # Clients
    "Client",
    "AsyncClient",
    # Contract / validator
    "Contract",
    "CompiledContract",
    "FieldDefinition",
    "FieldType",
    "MetricDefinition",
    "MetricType",
    "Transform",
    "TransformKind",
    "MaskStyle",
    # Models
    "ValidationResult",
    "Violation",
    "ViolationKind",
    "BatchIngestResponse",
    "IngestEventResult",
    "EgressOutcome",
    "EgressResponse",
    "AuditEntry",
    "ContractResponse",
    "VersionResponse",
    "VersionSummary",
    "IngestionStats",
    # Errors
    "ContractGateError",
    "HTTPError",
    "BadRequestError",
    "AuthError",
    "NotFoundError",
    "ConflictError",
    "ValidationFailedError",
    "PlanRequiredError",
    "ServerError",
    "ConnectionError",
    "ContractCompileError",
    # LLM (RFC-094)
    "LLMGate",
    "AsyncLLMGate",
    "LLMGateResult",
    "LLMResponseError",
    *_streaming_exports,
    "extract_json",
    "MAX_RETRIES_CAP",
    # Repeat-run route check
    "route_check",
    "RouteCheckResult",
    "RouteRecorder",
    "run_route_check",
]
