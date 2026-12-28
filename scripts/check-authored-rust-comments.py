#!/usr/bin/env python3
"""Enforce comments on authored Rust API and non-obvious runtime contracts.

The checker deliberately uses a small Rust-aware lexer instead of text grep.
It must distinguish source syntax from comments, attributes, macro token trees,
and shader/source strings before it can make useful claims about documentation.
"""

from __future__ import annotations
import argparse
from bisect import bisect_right
from dataclasses import dataclass, field
import json
from pathlib import Path
import posixpath
import re
import subprocess
import sys
from typing import Iterable, Iterator, Sequence

# The names the command line and the tests read; implementation modules own their state.
from rust_comment_model import (
    EXCLUDED_PREFIXES,
    AUTHORED_VENDOR_FILES,
    EXCLUDED_FILES,
    MARKERS,
    STOPWORDS,
    ATOMIC_ORDERINGS,
    IDENTIFIER_STOPLIST,
    CONTRACT_MARKERS,
    RUST_KEYWORDS,
    MAX_MARKER_LINES,
    MAX_MARKER_CHARACTERS,
    OPEN_TO_CLOSE,
    CLOSE_TO_OPEN,
    Token,
    Comment,
    Lexed,
    Diagnostic,
    Report,
    Span,
    MarkerInstance,
    Branch,
    Function,
    Module,
    SourceUnit,
    AnalysisError,
)
from rust_comment_lexer import (
    lex_rust,
    _delimiter_pairs,
    _attributes,
)
from rust_comment_sources import (
    _normalize_path,
    _tracked_rust,
    _source_unit,
    _prelude,
    _attribute_texts,
    _doc_text,
)
from rust_comment_markers import (
    _marker_name,
    _marker_body,
    _substantive,
    _exact_identifier_tokens,
    _contiguous_line_comments_before,
    _marker_instances,
    _strict_prelude_instances,
    _first_body_instances,
    _marker_size_error,
    _semantic_tokens,
)
from rust_comment_items import (
    _find_body,
    _signature_start,
    _lexical_visibility,
)
from rust_comment_modules import (
    _preceding_attributes,
    _direct_test_item,
    _build_modules,
)
from rust_comment_functions import (
    _find_traits_and_impls,
    _functions,
    _non_safety_exempt_at,
    _function_effective_visibility,
)
from rust_comment_contracts import (
    _use_instances,
    _validate_instance_sizes,
    _attach_marker,
    _rule_for_marker,
    _nested_function_ranges,
    _function_body_tokens,
    _inside_ranges,
    _outside_ranges,
    _lock_identifiers,
    _atomic_sites,
    _release_tokens,
    _lock_validator,
    _ordering_validator,
    _lifecycle_validator,
)
from rust_comment_branches import (
    _selecting_tokens,
    _predicate_tokens,
    _first_body_comments,
    _contains,
    _ignored_result,
    _platform_tokens,
    _shared_when_instances,
    _branch_marker,
)
from rust_comment_control_flow import (
    _if_branches,
    _let_else_branches,
    _match_arms,
)
from rust_comment_analysis import (
    analyze_repository,
)
from rust_comment_cli import (
    _parser,
    main,
)

if __name__ == "__main__":
    raise SystemExit(main())
