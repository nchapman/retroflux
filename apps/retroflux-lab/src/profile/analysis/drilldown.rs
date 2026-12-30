//! Optional port hints. Recipes are identifiers for humans, never commands.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{BTreeSet, identifier};

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Drilldown {
    pub(super) counter: String,
    #[serde(default)]
    pub(super) groups: Vec<String>,
    recipe: Option<String>,
}

pub(super) fn validate(hints: &[Drilldown]) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    if hints.len() > 768
        || hints.iter().any(|hint| {
            !identifier(&hint.counter)
                || !seen.insert(&hint.counter)
                || (hint.groups.is_empty() && hint.recipe.is_none())
                || hint.recipe.as_deref().is_some_and(|id| !identifier(id))
                || hint.groups.len() > 16
                || hint.groups.iter().any(|g| !identifier(g) || g.len() > 121)
                || hint.groups.iter().collect::<BTreeSet<_>>().len() != hint.groups.len()
        })
    {
        return Err("invalid or duplicate counter drill-down".into());
    }
    Ok(())
}

pub(super) fn summary(mut leads: Value, hints: Vec<Drilldown>) -> Value {
    if !hints.is_empty() {
        leads["drilldowns"] = json!(hints);
    }
    leads
}

pub(super) fn focus(insights: &mut Value, hints: &[Drilldown], counter: &str) {
    let Some(hint) = hints.iter().find(|h| h.counter == counter) else {
        return;
    };
    // Point into this exact window's distributions rather than duplicating bucket matrices.
    let groups: Vec<_> = hint
        .groups
        .iter()
        .map(|group| {
            let total = &insights["distributions"][group]["total"];
            json!({"group":group, "measured":!total.is_null(), "total":total})
        })
        .collect();
    insights["focus"]["drilldown"] = json!({"groups":groups, "recipe":hint.recipe});
}
