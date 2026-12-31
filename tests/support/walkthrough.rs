//! Public examples are produced from the fictional household, never from a running installation.
use super::*;
use app::household::planning::{Edit, Rule, Snapshot, Stage, forecast};

pub(super) fn export(name: &str, data: impl AsRef<[u8]>) -> Result<()> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("demo/generated");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(name), data)?;
    Ok(())
}

#[laravel::test(app=home)]
async fn walkthrough_forecasts(app: Application) -> Result<()> {
    app.travel_to("2027-01-20T12:00:00Z".parse::<laravel::time::Timestamp>()?);
    change(&app, 1, json!({"action":"demo","enabled":true})).await;
    let board = board(&app, 1).await;
    assert_eq!(board["ledger"]["demo"], true);
    let mut state: Snapshot = serde_json::from_value(board["ledger"]["state"].clone())?;
    let porto = state.cards.iter().find(|c| c.rule.id == 5).unwrap();
    let mut trips = Vec::new();
    for (start, end, due) in [
        ("2027-05-08", "2027-05-15", "2027-04-30"),
        ("2027-05-15", "2027-05-22", "2027-04-30"),
        ("2027-07-08", "2027-07-15", "2027-06-30"),
    ] {
        for price in [1200, 1500, 2000, 2600] {
            let rule = Rule {
                status: Stage::Active,
                fixed: true,
                target: Some(price * 100),
                travel_start: Some(start.into()),
                travel_end: Some(end.into()),
                deadline: Some(due.into()),
                ..porto.rule.clone()
            };
            let trial = forecast::compare(
                &state,
                &Edit::Holiday {
                    rule: rule.clone(),
                    cushion: None,
                },
            )
            .unwrap();
            trips.push(
                json!({"rule":rule, "plan":trial.after, "allowed":trial.allowed, "ceiling":trial.suggested_price}),
            );
        }
    }
    let checks = [80, 100, 130, 160].map(|price| forecast::purchase(&state, price * 100).unwrap());
    assert_eq!(checks[0].left, Some(6000));
    assert_eq!(checks[2].fits, Some(false));
    assert_eq!(trips[1]["plan"]["schedule"][0]["amounts"]["5"], 37500);
    assert_eq!(trips[3]["allowed"], false);
    let orders =
        [vec![2, 3, 1, 4], vec![3, 2, 1, 4]].map(|ids| forecast::compare(&state, &Edit::Order { ids }).unwrap().after);
    let mut example =
        json!({"state":state,"base":forecast::baseline(&state).unwrap(),"orders":orders,"trips":trips,"checks":checks});
    // Higher monthly essentials leave less room for the original allocations.
    state.profile.as_mut().unwrap().essentials += 15_000;
    let recovery = forecast::compare(&state, &Edit::Replan).unwrap();
    assert!(recovery.allowed);
    example["recovery"] = json!({"before":recovery.before, "after":recovery.after});
    if std::env::var_os("HUISIE_EXPORT_WALKTHROUGH").is_some() {
        export("forecast.json", serde_json::to_vec(&example)?)?;
    }
    Ok(())
}
