//! `skill-agent` "Coordination skill — poll the inbox before each commit":
//! the bundled coordination skill orders an inbox poll, and handling of any
//! feedback or freeze it returns, before every `git commit`.

fn coordination_skill() -> String {
    git_paw::skills::bundled_package("coordination")
        .map(|p| p.skill_md.content.to_string())
        .expect("the coordination skill is bundled")
}

/// The paragraph that starts with `lead`, up to the next heading, with
/// whitespace collapsed so the checks survive re-wrapping.
fn paragraph_from(skill: &str, lead: &str) -> String {
    let start = skill
        .find(lead)
        .unwrap_or_else(|| panic!("the skill has a `{lead}` paragraph"));
    let rest = &skill[start..];
    let end = rest.find("\n**Why").unwrap_or(rest.len());
    rest[..end].split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Scenario: Skill orders poll before commit.
#[test]
fn coordination_skill_orders_a_poll_before_each_commit() {
    let skill = coordination_skill();
    let rule = paragraph_from(&skill, "**Poll your inbox before every commit.**");

    assert!(
        rule.contains("before each `git commit`"),
        "the rule must place the poll before each commit: {rule}"
    );
    assert!(
        rule.contains("--agent {{BRANCH_ID}} poll"),
        "the rule must name the helper's poll: {rule}"
    );
    for message in ["agent.feedback", "orchestrator.freeze"] {
        assert!(
            rule.contains(message),
            "the rule must say to handle `{message}` first: {rule}"
        );
    }
    assert!(
        rule.contains("only then commit"),
        "the rule must put handling those messages ahead of the commit: {rule}"
    );
    // The receipt is the `since` polled with, so the skill must tell the
    // agent to poll again with the returned cursor before committing.
    let receipt = paragraph_from(&skill, "Your poll cursor is also your read receipt");
    assert!(
        receipt.contains("poll once more with the new `last_seq` right before you commit"),
        "the skill must order a second poll with the returned cursor: {receipt}"
    );

    // The rule sits in the commit guidance, ahead of any other commit advice
    // an agent reads after it.
    let cadence = skill
        .find("### Commit cadence")
        .expect("commit cadence section");
    let rule_at = skill
        .find("**Poll your inbox before every commit.**")
        .unwrap();
    let next_section = skill[cadence + 1..]
        .find("\n### ")
        .map_or(skill.len(), |i| cadence + 1 + i);
    assert!(
        (cadence..next_section).contains(&rule_at),
        "the rule belongs to the commit cadence guidance"
    );
}
