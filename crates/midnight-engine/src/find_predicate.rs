//! Find predicates reuse captured native facts, without panel folder exemptions.
use midnight_core::*;
use midnight_platform_common::{filter::CompiledFilter, filter_expression::CompiledExpression};

pub(super) enum Predicate {
    Name(CompiledFilter),
    Expression(CompiledExpression),
}
impl Predicate {
    pub(super) fn new(request: &FindRequest) -> Result<Self, String> {
        if request.name_mode == FilterMode::Expression {
            CompiledExpression::new(&request.masks, request.name_case_sensitive)
                .map(Self::Expression)
                .map_err(|error| {
                    format!(
                        "{} (bytes {}..{})",
                        error.message, error.span.start, error.span.end
                    )
                })
        } else {
            // Masks typed as plain text find the names that contain them.
            CompiledFilter::for_find(&PanelFilter {
                enabled: true,
                mode: request.name_mode,
                expression: request.masks.clone(),
                case_sensitive: request.name_case_sensitive,
            })
            .map(Self::Name)
        }
    }
    /// Whether a file described by its directory record must be opened before it is
    /// matched. A record's size, time and attributes can lag behind the file's own (a
    /// file still open for writing, a change made through another hard link), and a
    /// file it rejects is never looked at again; a name is always current. A name
    /// search opens only the files whose names match, to test their times.
    pub(super) fn needs_opened_file(&self, entry: &FindEntry, modified_within: bool) -> bool {
        match self {
            Self::Name(_) => modified_within && self.matches(entry),
            Self::Expression(expression) => modified_within || expression.reads_file_facts(),
        }
    }
    pub(super) fn matches(&self, entry: &FindEntry) -> bool {
        match self {
            Self::Name(filter) => entry
                .path
                .file_name()
                .is_some_and(|name| filter.selects(name)),
            Self::Expression(expression) => {
                let mut native = Entry::new(EntryId(0), entry.path.clone(), entry.kind);
                native.metadata = entry.metadata.clone();
                expression.matches(&native)
            }
        }
    }
}
