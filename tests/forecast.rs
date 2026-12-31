use app::household::planning::{
    Bill, Card, Edit, Frequency, Income, Profile, Rule, Snapshot, Stage,
    forecast::{baseline, compare, purchase},
};

fn goal(id: i64, name: &str, gap: i64, monthly: i64, minimum: i64) -> Card {
    Card {
        rule: Rule {
            id,
            name: name.into(),
            status: Stage::Active,
            target: (gap > 0).then_some(gap * 100),
            monthly: monthly * 100,
            minimum: minimum * 100,
            ..Rule::default()
        },
        ..Card::default()
    }
}

fn january() -> Snapshot {
    Snapshot {
        today: "2027-01-02".into(),
        profile: Some(Profile {
            as_of: "2027-01-02".into(),
            balance: Some(70_000),
            next_pay: Some("2027-01-25".into()),
            check_time: None,
            income: 200_000,
            incomes: vec![],
            essentials: 110_000,
            floor: 40_000,
            cushion: 10_000,
            cushion_exceptions: Default::default(),
            limit: Some(20_000),
            spent: 6_000,
            bills: vec![Bill {
                name: "Insurance".into(),
                date: "2027-01-20".into(),
                amount: 20_000,
                repeat: Frequency::Once,
            }],
        }),
        cash: Some(70_000),
        spent: 6_000,
        held: 0,
        grocery_held: 0,
        pending: 0,
        cards: vec![
            goal(1, "Emergency", 0, 150, 150),
            goal(2, "Car", 1500, 250, 50),
            goal(3, "Home", 4800, 400, 200),
        ],
    }
}

fn may(price: i64, cushion: Option<i64>) -> Edit {
    Edit::Holiday {
        rule: Rule {
            deadline: Some("2027-04-30".into()),
            fixed: true,
            deposit: Some(30_000),
            deposit_by: Some("2027-02-10".into()),
            travel_start: Some("2027-05-08".into()),
            travel_end: Some("2027-05-15".into()),
            ..goal(0, "May holiday", price, 0, 0).rule
        },
        cushion,
    }
}

#[test]
fn at_the_shop_category_room_is_not_a_cash_guarantee() {
    let mut state = january();
    let first = purchase(&state, 8000).unwrap();
    assert_eq!(
        (first.left, first.low, first.headroom, first.maximum, first.fits),
        (Some(6000), Some(42000), Some(2000), Some(10000), Some(true))
    );
    assert_eq!(first.low_date, "2027-01-20");
    let other = purchase(&state, 12000).unwrap();
    assert_eq!(
        (other.left, other.low, other.headroom, other.fits),
        (Some(2000), Some(38000), Some(-2000), Some(false))
    );
    assert_eq!(state, january());
    state.pending = 1;
    assert_eq!(purchase(&state, 8000).unwrap().fits, None);
    assert!(!compare(&state, &may(1200, None)).unwrap().allowed);
    state.pending = 0;
    state.cash = None;
    let check = purchase(&state, 8000).unwrap();
    assert_eq!((check.fits, check.left, check.maximum), (None, Some(6000), None));
    assert!(purchase(&state, -100).is_err());
}

#[test]
fn staged_payments_and_catch_up_do_not_imply_deposits() {
    let state = january();
    let trial = compare(&state, &may(1200, None)).unwrap();
    assert!(trial.allowed);
    let unchanged = trial.unchanged_trip.unwrap();
    assert_eq!((unchanged.deposit_gap, unchanged.due_gap), (20_000, 80_000));
    let after = trial.after;
    for (i, payday) in after.schedule[..12].iter().enumerate() {
        let amounts = payday.amounts.values().copied().collect::<Vec<_>>();
        let row = match i {
            0..=3 => vec![30000, 15000, 15000, 20000],
            4..=5 => vec![0, 15000, 45000, 20000],
            _ => vec![0, 15000, 0, 60000],
        };
        assert_eq!(amounts, row, "{}", payday.date);
        assert!(payday.free >= 10_000);
    }
    assert_eq!(after.goal(2).unwrap().funded.as_deref(), Some("2027-06-25"));
    assert_eq!(after.goal(3).unwrap().funded.as_deref(), Some("2027-12-25"));
    assert_eq!(after.goal(0).unwrap().funded.as_deref(), Some("2027-04-25"));
    assert!(state.cards.iter().all(|c| c.actual == 0));
}

#[test]
fn bigger_trip_needs_a_smaller_cushion_or_delays_the_car() {
    let state = january();
    let trial = compare(&state, &may(1500, None)).unwrap();
    assert_eq!(trial.suggested_price, Some(120_000));
    assert_eq!(trial.suggested_cushion, Some(5_000));
    assert_eq!(trial.after.goal(2).unwrap().funded.as_deref(), Some("2027-07-25"));
    let revised = compare(&state, &may(1500, Some(5000))).unwrap();
    assert!(revised.allowed);
    assert_eq!(revised.after.goal(2).unwrap().funded.as_deref(), Some("2027-06-25"));
    assert_eq!(revised.after.goal(3).unwrap().funded.as_deref(), Some("2027-12-25"));
    for row in &revised.after.schedule[..6] {
        assert_eq!(row.free, 5000);
        assert_eq!(row.cushion, 5000);
    }
    assert!(revised.after.schedule[6..].iter().all(|row| row.cushion == 10000));
}

#[test]
fn only_cleared_paydays_can_cover_the_bill() {
    let mut edit = may(1200, Some(0));
    if let Edit::Holiday { rule, .. } = &mut edit {
        rule.deadline = Some("2027-03-10".into())
    }
    let trial = compare(&january(), &edit).unwrap();
    assert!(!trial.allowed);
    assert_eq!(trial.after.goal(0).unwrap().due_gap, 20000);
    let mut state = january();
    state.profile.as_mut().unwrap().next_pay = Some("2027-02-11".into());
    let trial = compare(&state, &may(1200, None)).unwrap();
    assert_eq!(trial.after.goal(0).unwrap().deposit_gap, 30000);
    assert!(trial.after.blocked.unwrap().contains("2027-02-10"));
}

#[test]
fn moving_a_card_changes_only_the_preview_protects_minimums_and_stops_at_target() {
    let mut state = january();
    state.cards = vec![goal(1, "Sofa", 500, 250, 50), goal(2, "Bike", 500, 50, 50)];
    state.profile.as_mut().unwrap().income = 150000;
    let preview = compare(&state, &Edit::Order { ids: vec![2, 1] }).unwrap();
    assert!(preview.allowed);
    assert_eq!(preview.after.goal(1).unwrap().funded.as_deref(), Some("2027-04-25"));
    assert_eq!(preview.after.goal(2).unwrap().funded.as_deref(), Some("2027-02-25"));
    let amounts: Vec<_> = preview
        .after
        .schedule
        .iter()
        .take(5)
        .map(|p| (p.amounts[&1], p.amounts[&2]))
        .collect();
    assert_eq!(
        amounts,
        vec![(5000, 25000), (5000, 25000), (30000, 0), (10000, 0), (0, 0)]
    );
    assert_eq!(state.cards[0].rule.name, "Sofa");
    assert!(compare(&state, &Edit::Order { ids: vec![2, 2] }).is_err());
    state.cards[0].rule.fixed = true;
    state.cards[0].rule.deadline = Some("2027-03-31".into());
    let protected = compare(&state, &Edit::Order { ids: vec![2, 1] }).unwrap();
    assert_eq!(protected.after.goal(1).unwrap().funded.as_deref(), Some("2027-03-25"));
    assert_eq!(protected.after.schedule[0].amounts[&1], 12500);
    assert_eq!(protected.after.schedule[1].amounts[&2], 17500);
    assert_eq!(protected.after.schedule[2].amounts[&1], 25000);
    assert_eq!(protected.after.schedule[3].amounts[&2], 10000);
}

#[test]
fn stale_snapshots_and_unknowns_never_produce_a_yes() {
    let mut state = january();
    state.today = "2027-01-26".into();
    assert_eq!(purchase(&state, 100).unwrap().fits, None);
    state = january();
    state.pending = 1;
    assert_eq!(purchase(&state, 100).unwrap().fits, None);
    state.pending = 0;
    state.profile.as_mut().unwrap().next_pay = Some("2027-01-31".into());
    let plan = baseline(&state).unwrap();
    assert_eq!(plan.schedule[1].date, "2027-02-28");
    assert_eq!(plan.schedule[2].date, "2027-03-31");
}

#[test]
fn the_holiday_ceiling_is_a_limit_and_changes_with_payment_terms() {
    use app::household::planning::forecast::holiday_ceiling;
    let state = january();
    let Edit::Holiday { mut rule, .. } = may(1200, None) else {
        unreachable!()
    };
    rule.target = None;
    assert_eq!(holiday_ceiling(&state, &rule, None).unwrap(), Some(120000));
    assert_eq!(holiday_ceiling(&state, &rule, Some(5000)).unwrap(), Some(150000));
    rule.deadline = Some("2027-03-10".into());
    assert_eq!(holiday_ceiling(&state, &rule, Some(0)).unwrap(), Some(100000));
    rule.deposit_by = Some("2027-01-10".into());
    assert_eq!(holiday_ceiling(&state, &rule, None).unwrap(), None);
}

#[test]
fn separate_salaries_land_on_their_own_dates_and_fund_once_per_month() {
    let mut state = january();
    state.cards.clear();
    let p = state.profile.as_mut().unwrap();
    p.income = 100_000;
    p.next_pay = Some("2027-01-05".into());
    p.incomes = vec![Income {
        name: "Second pay".into(),
        amount: 100_000,
        date: "2027-01-23".into(),
    }];
    // €700 + €1000 - €1100 on the 5th - €200 insurance on the 20th. The second pay comes later.
    let plan = baseline(&state).unwrap();
    assert_eq!(plan.low, Some(40_000));
    assert_eq!(plan.low_date, "2027-01-20");
    assert_eq!(plan.schedule[0].capacity, 70_000);
    assert_eq!(plan.schedule[1].capacity, 90_000);
    assert_eq!(purchase(&state, 100).unwrap().fits, Some(false));
    state.profile.as_mut().unwrap().incomes[0].date = "2027-01-18".into();
    let before = baseline(&state).unwrap();
    assert_eq!(before.low, Some(60_000));
    assert_eq!(before.low_date, "2027-01-05");
    assert_eq!(purchase(&state, 100).unwrap().fits, Some(true));
}

#[test]
fn earlier_income_is_counted_once_and_needs_reconfirming_after_its_date() {
    let mut state = january();
    state.cards.clear();
    let p = state.profile.as_mut().unwrap();
    p.incomes = vec![Income {
        name: "Other".into(),
        amount: 30_000,
        date: "2027-01-15".into(),
    }];
    let result = baseline(&state).unwrap();
    assert_eq!(result.low, Some(70_000));
    assert_eq!(result.schedule[0].capacity, 120_000);
    state.today = "2027-01-16".into();
    assert_eq!(purchase(&state, 100).unwrap().fits, None);
}

#[test]
fn a_delayed_first_payday_keeps_recurring_income_and_bills_through_the_last_cycle() {
    let mut state = january();
    let p = state.profile.as_mut().unwrap();
    p.next_pay = Some("2027-07-25".into());
    p.bills[0].repeat = Frequency::Monthly;
    p.incomes.push(Income {
        name: "Other".into(),
        amount: 30_000,
        date: "2027-01-15".into(),
    });

    let plan = baseline(&state).unwrap();
    assert_eq!(plan.schedule.len(), 60);
    assert!(plan.schedule.iter().all(|pay| pay.capacity == 100_000));
}

#[test]
fn future_income_cannot_pay_for_a_goal_before_it_arrives() {
    let mut state = january();
    state.cards = vec![goal(1, "Laptop", 500, 300, 0)];
    let p = state.profile.as_mut().unwrap();
    p.next_pay = Some("2027-01-05".into());
    p.income = 110_000;
    p.incomes = vec![Income {
        name: "Second pay".into(),
        amount: 100_000,
        date: "2027-01-23".into(),
    }];
    let plan = baseline(&state).unwrap();
    assert!(plan.blocked.is_some());
    let ranked = compare(&state, &Edit::Replan).unwrap();
    assert!(ranked.after.schedule[0].amounts[&1] <= 10_000);
}
