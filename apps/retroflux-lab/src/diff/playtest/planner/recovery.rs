//! Separate the decision to abandon play from the choice of a retry point.
use super::{AppResult, Boundary, Instant, Journal, Planner, Review, Value, ask, json, parse};

pub(super) const DIAGNOSE: &str = "2. branch: Compare movement against landmarks; scrolling is progress. Do not infer lives from an unidentified counter. Keep and adapt if blocked but still in control. Allow automatic transitions, entrances and celebrations to finish. Loss of control alone does not prove failure. Choose recover only for a clear failure (e.g. collision or fall followed by loss of control, respawn, or sustained failed attempts with no progress). State the visible cause in assessment. A separate review will choose where to resume. If unsure, keep.\n";

// Only narrow the normal rewind frontier: never resurrect an exhausted fork.
pub(super) fn shortlist(
    window: &[Boundary],
    targets: &[(String, usize)],
    loss: Option<usize>,
) -> Vec<(String, usize)> {
    let mut eligible = targets
        .iter()
        .rev()
        .map(|(_, i)| *i)
        .filter(|&i| window[i].image.is_some() && window[i + 1].image.is_some());
    let Some(nearest) = eligible.next() else {
        return Vec::new();
    };
    let mut choices = vec![("nearest".into(), nearest)];
    let earlier = eligible.next();
    if let Some(i) = earlier {
        choices.push(("earlier".into(), i));
    }
    // A death animation can put many newer decisions between the last
    // opportunity to avoid the loss and the first clear evidence of it.
    if let Some(oldest) = eligible.next_back() {
        let index = eligible.find(|i| Some(*i) == loss).unwrap_or(oldest);
        choices.push(("earliest".into(), index));
    }
    choices
}

impl Planner<'_> {
    pub(super) fn recover(
        &self,
        mut request: Value,
        targets: &[(String, usize)],
        diagnosis: &str,
        deadline: Instant,
        capture: &mut Option<Journal>,
    ) -> AppResult<Review> {
        eprintln!("Planner failure diagnosis: {diagnosis:?}");
        let mut content = vec![
            json!({"type":"text", "text":format!("{}\nFailure diagnosis: {diagnosis}", self.context)}),
        ];
        for (name, i) in targets {
            let before = &self.window[*i];
            let after = &self.window[i + 1];
            let cue = if before.lost_control() {
                " Control was lost on this move."
            } else {
                ""
            };
            let label = format!(
                "{name}: Before frame {}. Prior failed starts: {:?}. Responsive alternatives: {:?}.",
                before.frame, before.failed, before.responsive_choices
            );
            let result = format!(
                "{name}: After frame {} playing {}.{cue}",
                after.frame, after.buttons
            );
            for (text, picture) in [(label, before), (result, after)] {
                content.push(json!({"type":"text", "text":text}));
                content.push(json!({"type":"image_url", "image_url":{"url":picture.image}}));
            }
        }
        request["messages"] = json!([
            {"role":"system", "content":format!("Compare pairs of actual played pictures. Each pair shows one move, not alternative futures. Choose branch: the nearest Before picture where a DIFFERENT move can still prevent the diagnosed failure. Prefer the fork before control loss over a later respawn. Go earlier if already doomed or repeatedly unsuccessful. Explain in assessment. Coach from the chosen Before picture, not the After picture. Keep progress empty.\n{}",super::ADVISE)},
            {"role":"user", "content":content}
        ]);
        let fields = &mut request["response_format"]["json_schema"]["schema"]["properties"];
        fields["branch"]["enum"] = json!(targets.iter().map(|(name, _)| name).collect::<Vec<_>>());
        fields["evidence_frame"]["enum"] = json!([0]);
        let review = parse(
            &ask(capture, "recovery", &self.chat, &request, deadline)?,
            &[0],
        )?;
        if !targets
            .iter()
            .any(|(name, _)| Some(name) == review.branch.as_ref())
        {
            return Err("invalid planner recovery target".into());
        }
        Ok(review)
    }
}
