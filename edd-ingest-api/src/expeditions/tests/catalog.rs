//! A trip beside a catalog that changes meanwhile, in an isolated `PostgreSQL`.
use super::{
	requests::{Server, plan, soon},
	*,
};
use crate::{
	plotted_routes::baselines::tests::{
		Catalog, PLACE, address, catalog, honk, message, name, public_route,
	},
	tests::Temp,
};
use edd_galaxy_model::eddn;
use std::time::Duration;

fn id(number: u32) -> i64 {
	i64::try_from(address(number)).unwrap()
}

/// The public report of the same scan.
fn public_scan(event: &Value, number: u32) -> eddn::Message {
	let mut fields = event.clone();
	fields["StarSystem"] = json!(name(number));
	fields["StarPos"] = json!(PLACE);
	fields["BodyName"] = json!(format!("{} {}", name(number), event["BodyID"]));
	message("journal/1", &fields)
}

fn public_honk(event: &Value, number: u32) -> eddn::Message {
	honk(
		number,
		event["timestamp"].as_str().unwrap().parse().unwrap(),
	)
}

/// One stop's rows as `what outcome reason`.
fn rows(stop: &Value) -> Vec<String> {
	let text = |value: &Value| value.as_str().unwrap_or("-").to_owned();
	let rows = stop["changes"].as_array().unwrap().iter();
	rows.map(|row| {
		format!(
			"{} {} {} {}",
			row["count"],
			text(&row["what"]),
			text(&row["outcome"]),
			text(&row["reason"])
		)
	})
	.collect()
}

async fn check(server: &Server) {
	let worker = server.own.worker.as_ref().unwrap();
	assert!(worker.check_now().await.unwrap());
}

/// What each stop started with.
fn before(trip: &Value) -> Vec<Value> {
	let stops = trip["stops"].as_array().unwrap().iter();
	stops
		.map(|stop| {
			json!([
				stop["comparison"]["start"],
				stop["comparison"]["before_plot"]
			])
		})
		.collect()
}

/// The confirmed changes of the stops together, and those of the total.
fn confirmed(trip: &Value) -> (u64, u64) {
	let sum = |rows: &Value| -> u64 {
		let rows = rows.as_array().unwrap().iter();
		rows.filter(|row| row["outcome"] == "confirmed")
			.map(|row| row["count"].as_u64().unwrap())
			.sum()
	};
	let stops = trip["stops"].as_array().unwrap().iter();
	(
		stops.map(|stop| sum(&stop["changes"])).sum(),
		sum(&trip["on_plan"]["changes"]),
	)
}

/// The route to 3 is looked up, and then becomes public before the trip starts.
async fn plotted_before(server: &Server, catalog: &mut Catalog) -> anyhow::Result<()> {
	server.plot(Utc::now(), &[1, 3].map(address)).await;
	for _ in 0..200 {
		if server.own.files.plots()?[0].systems[1].1.is_some() {
			let route = public_route(&[1, 3]);
			catalog.writer.messages(vec![route]).await?;
			return Ok(());
		}
		tokio::time::sleep(Duration::from_millis(25)).await;
	}
	anyhow::bail!("the route was not looked up")
}

#[tokio::test]
#[ignore = "explicit isolated PostgreSQL expedition proof"]
async fn only_public_additions_matching_the_journal_are_confirmed() -> anyhow::Result<()> {
	let mut catalog = catalog().await?;
	let temp = Temp::new();
	let server = Server::open(&temp, Some(catalog.reader.clone()));
	let public = catalog.stored().await?;

	plotted_before(&server, &mut catalog).await?;

	let stops = [address(2), address(3), address(5), address(6), u64::MAX];
	let stops: Vec<_> = stops.iter().map(|address| ("lead", *address)).collect();
	let (_, started) = server.change(&plan(&stops)).await;
	check(&server).await;
	let start = server.trip().await;
	assert_eq!(start["id"], started["selected"]["id"]);
	assert_eq!(start["baseline"]["status"], "complete");
	assert_eq!(start["baseline"]["is_whole_catalog"], true);
	assert_eq!(
		(&start["baseline"]["checked"], &start["baseline"]["systems"]),
		(&json!(4), &json!(5))
	);
	let before = |trip: &Value| -> Vec<Value> {
		let stops = trip["stops"].as_array().unwrap().iter();
		stops
			.map(|stop| {
				json!([
					stop["comparison"]["start"],
					stop["comparison"]["before_plot"]
				])
			})
			.collect()
	};
	let compared = before(&start);
	assert_eq!(compared[0][0]["catalog"]["reported_total"], 9);
	assert_eq!(compared[1][0]["catalog"]["route_only"], true);
	assert_eq!(compared[1][1]["class"], "not_in_catalog");
	assert_eq!(compared[2][0]["catalog"], Value::Null);
	assert_eq!(compared[4], json!([null, null]));
	// Neither the plot nor the trip is in the catalog.
	assert_eq!(catalog.stored().await?.len(), public.len() + 1);

	let scan_2 = soon(1, scan(0, id(2), 1));
	let honk_3 = soon(3, super::honk(0, id(3), 7));
	let honk_5 = soon(5, super::honk(0, id(5), 7));
	let scan_5 = soon(6, scan(0, id(5), 1));
	server.play(&[
		soon(0, jump(0, id(2))),
		scan_2.clone(),
		soon(2, jump(0, id(3))),
		honk_3.clone(),
		soon(4, jump(0, id(5))),
		honk_5.clone(),
		scan_5.clone(),
	]);
	// Somebody else scans in 2 and counts the bodies of 6.
	let other = soon(-30, scan(0, id(2), 2));
	catalog
		.writer
		.messages(vec![
			public_scan(&scan_2, 2),
			public_scan(&other, 2),
			public_honk(&honk_3, 3),
			honk(6, Utc::now()),
		])
		.await?;
	check(&server).await;
	let trip = server.trip().await;
	let found: Vec<_> = trip["stops"].as_array().unwrap().iter().map(rows).collect();
	assert_eq!(
		found[0],
		[
			"1 system already_public -",
			"1 body confirmed -",
			"1 body unresolved no_observation",
		]
	);
	assert_eq!(
		found[1],
		["1 system unresolved route", "1 body_count confirmed -",]
	);
	assert_eq!(
		found[2],
		[
			"1 system not_published -",
			"1 body_count not_published -",
			"1 body not_published -",
		]
	);
	assert_eq!(
		found[3],
		[
			"1 system unresolved no_observation",
			"1 body_count unresolved no_observation",
		]
	);
	// The catalog can't have this address, and nobody was there.
	assert_eq!(found[4], Vec::<String>::new());
	assert_eq!(before(&trip), compared, "the start stays as it was");

	server.own.check();
	close_for_restart(server).await;
	publish_after_the_end(
		catalog,
		&temp,
		&trip,
		// The later one first. A check in the background can come between the two, and
		// must not see the count with a time of its own.
		vec![public_scan(&scan_5, 5), public_honk(&honk_5, 5)],
	)
	.await
}

/// Dropping the routes closes the queues, but the workers can still publish
/// through .incoming. The next server will have a different writer lock.
async fn close_for_restart(server: Server) {
	let writers = Arc::downgrade(&server.own.files.lock);
	drop(server);
	tokio::time::timeout(Duration::from_secs(5), async {
		while writers.upgrade().is_some() {
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
	})
	.await
	.expect("previous companion writers did not exit before restart");
}

/// The server starts again, and the trip ends before the last reports are public.
async fn publish_after_the_end(
	mut catalog: Catalog,
	temp: &Temp,
	trip: &Value,
	reports: Vec<eddn::Message>,
) -> anyhow::Result<()> {
	let compared = before(trip);
	let server = Server::open(temp, Some(catalog.reader.clone()));
	let again = server.trip().await;
	assert_eq!(before(&again), compared);
	assert_eq!(again["on_plan"], trip["on_plan"]);
	let finish = json!({"action": "finish", "expedition": trip["id"]});
	assert_eq!(server.change(&finish).await.0, StatusCode::OK);
	catalog.writer.messages(reports).await?;
	check(&server).await;
	let query = format!("?expedition={}", trip["id"].as_str().unwrap());
	let (_, late) = server.get(&query).await;
	let late = &late["selected"];
	assert_eq!(
		rows(&late["stops"][2]),
		[
			"1 system confirmed -",
			// The system has the time of the later scan.
			"1 body_count unresolved other_report",
			"1 body confirmed -",
		]
	);
	assert_eq!(before(late), compared);
	assert_eq!(confirmed(late), (4, 4));
	catalog.pg.stop().await?;

	// Without the database the trip can still be read and changed.
	let worker = server.own.worker.as_ref().unwrap();
	worker.check_now().await.unwrap_err();
	let resume = json!({"action": "resume", "expedition": trip["id"]});
	let (status, resumed) = server.change(&resume).await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(before(&resumed["selected"]), compared);
	Ok(())
}
