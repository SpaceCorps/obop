---
title: "Background jobs and schedules in obop: leases, retries and dead letters"
description: "How obop runs background jobs and schedules: leases and fencing, retries with backoff, cron in a named time zone, process roles, and how failed jobs show up."
screenshot: "/blog/obop-background-jobs-and-schedules/jobs-queues.png"
date: "2027-01-01"
author: "obop"
---

Background jobs and schedules in obop are how work runs outside a web request, and how a failure stays visible afterwards. This post explains the job store, what happens when a job fails, how cron schedules behave, how to start the processes that do the work and what is not built yet.

## What is a job in obop?

A job is a row in a table. It has a queue, a kind, a JSON payload, a state and a time when it is due. The states are `queued`, `running`, `done` and `dead`. The code lives in the [obop-jobs crate](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-jobs/src/lib.rs), and the design is record D100 in the [decision register](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md). That record is still marked as proposed.

There are two stores with the same rules and shared tests. On PostgreSQL the tables live in their own schema and workers claim rows with [`FOR UPDATE SKIP LOCKED`](https://www.postgresql.org/docs/current/sql-select.html#SQL-FOR-UPDATE-SHARE), so two claimers never get the same job. On [SQLite](https://www.sqlite.org/lang_transaction.html) one writer claims inside a `BEGIN IMMEDIATE` transaction. No separate broker is needed. For background on the technique, the PGCon talk [Queues in PostgreSQL](https://www.youtube.com/watch?v=B81nQLg4RuU) is about exactly this kind of table.

<figure>
<img src="/blog/obop-background-jobs-and-schedules/lifecycle.png" alt="Diagram, not a screenshot: a job moves from queued to running under a lease, then to done, back to queued after a retry, or to dead." width="1200" height="560" style="max-width:100%;height:auto">
<figcaption>Diagram of the life of a job.</figcaption>
</figure>

## What stops two workers from running the same job?

A worker does not own a job. It borrows it under a lease. While the lease runs, nobody else takes the job. If the process dies, the lease runs out and another worker picks the job up.

A lease alone has a gap. A worker that was paused for too long may wake up and write, after someone else has taken over. obop closes that with a fence, a number that goes up on every claim. Each write by the holder names its fence, and a stale holder is refused. Martin Kleppmann's article on [distributed locking and fencing tokens](https://martin.kleppmann.com/2016/02/08/how-to-do-distributed-locking.html) describes the general problem well.

A handler that writes to PostgreSQL can also check the fence inside its own transaction, so the write is made by the current holder or not at all. Delivery is still at least once. A handler with an outside side effect, such as a call to another service, must be safe to run twice.

The default lease is 60 seconds, and a heartbeat renews it at a third of that while the handler runs.

## What happens when a job fails?

A handler ends an attempt in one of four ways:

- **Done**: the work is finished.
- **More**: progress was made and more remains, so the job goes back to its queue.
- **Blocked**: the job cannot run now for an outside reason. It waits, and no failure is counted.
- **Failed**: either retriable or permanent.

A permanent failure, such as invalid input, dead-letters the job at once. A retriable one waits and tries again. By default a job gets five attempts. The delay starts at 5 seconds and grows by a factor of four each time, up to two hours, with a little jitter taken off. A `Retry-After` from a server is honoured, cut to 24 hours. The AWS article on [exponential backoff and jitter](https://aws.amazon.com/blogs/architecture/exponential-backoff-and-jitter/) explains why the jitter is there.

A dead job is not deleted. It keeps its reason and its attempt history. An administrator can run it again from the Jobs page or with `obop call job revive`.

## How do schedules work?

A schedule puts a job in a queue at each slot. The timetable is a five-field [cron expression](https://man7.org/linux/man-pages/man5/crontab.5.html), a macro such as `@daily`, or `@every 5m`. A cron expression is read on the wall clock of a named [IANA time zone](https://www.iana.org/time-zones), from a database compiled into the binary. The [timetable source](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-jobs/src/timetable.rs) follows the Vixie cron rules for daylight saving changes: a daily job set to a skipped hour fires once after the gap, and one set to a repeated hour fires once.

Any number of processes may run a scheduler. The slot is the job's unique key, so one slot makes one job however many schedulers race.

When nothing was running at slot time, each schedule has a policy. `skip`, the default, drops missed slots, although the latest one still runs if it is at most 60 seconds late. `catch_up` runs once for the latest slot and drops the earlier ones.

```bash
obop call schedule create name=nightly-report queue=reports \
  kind=build_summary timetable="0 6 * * *" zone=Europe/Stockholm
```

The command needs the `--db` and `--token` options of any [obop call](/docs/agents/cli/). Creating a schedule does not create the code that runs the job, which is the next point.

<figure>
<img src="/blog/obop-background-jobs-and-schedules/schedules.png" alt="Real screenshot of the schedules list in the back office of a local obop build, with sample schedules, their queues, timetables and next slots." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of sample schedules on a local instance.</figcaption>
</figure>

## Who writes the code that runs a job?

The stock binary has no job handlers of its own. Handlers come from native modules in a [customer build](https://github.com/SpaceCorps/obop/blob/main/docs/CUSTOMER-BUILDS.md), a build of obop that adds your own Rust modules. A module declares its handlers and schedules in code. The [example visits module](https://github.com/SpaceCorps/obop/blob/main/src/examples/native-build/native/visits/src/lib.rs) books an inspection every morning at 06:00 Stockholm time. It also shows a handler that acts as a named account, so that the log says who did the work.

Run the stock binary with every role and it says that no job handler is registered and starts no worker thread. The Jobs page says the same, and queued jobs wait. In the screenshots here, that is why jobs pile up in one queue.

A declared schedule that a build no longer declares is paused at start, and resumed when a build declares it again. A job whose kind has no handler in a process is parked, not failed.

[Modules from the marketplace](/blog/modules-and-marketplace/) are a different thing: they are manifests of data and forms, not Rust handlers.

## How do you start the workers?

By default `obop serve` only serves HTTP. Background roles are switched on with a flag or with `OBOP_ROLES`:

```bash
obop migrate jobs
obop serve --roles all
```

`scheduler` fires due schedules, `workers` claims and runs jobs, `jobs` means both, and `all` adds the web server. You can run them on separate machines against one database. The migration installs the job tables. SQLite applies it on start, while PostgreSQL needs the command or `--auto-migrate`. The [deployment guide](https://github.com/SpaceCorps/obop/blob/main/docs/DEPLOY.md) lists the settings and the grants a restricted database role needs. By default one process runs at most four handlers at once, and limits are per process.

On stop, a process stops claiming, waits up to 30 seconds for running handlers and gives back the leases it still holds.

Job tables are not in `obop backup`. After a restore the queues are empty, and schedules you made by command have to be made again. See [backups and restore](/blog/backups-restore-and-migrations/).

## How do you see failures?

The Jobs app in the back office shows each queue with its waiting, running, done and dead jobs. Only people with `jobs.admin` see it. You can pause a queue with a reason, which stops claims but still accepts new jobs.

<figure>
<img src="/blog/obop-background-jobs-and-schedules/jobs-queues.png" alt="Real screenshot of the Jobs page in the back office of a local obop build with two sample queues, one paused and one with waiting jobs, and a notice that no app can run them." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of the Jobs page with sample data.</figcaption>
</figure>

Agents are limited on purpose. An agent may pause a queue or a schedule, because stopping is the safe direction. Resuming or running a dead job again waits for a person, as in the [approval flow](/blog/how-obop-agents-propose-and-people-approve/). Schedule changes are written to the [security log](/docs/reference/security/). For health and metrics of the process itself, see [monitoring an obop instance](/blog/monitoring-an-obop-instance/).

## What is not built yet?

- The older connector delivery queue has not been moved onto this job store.
- There is no cancel command and no run-now command.
- Concurrency limits across processes are not built.
- The decision record says the PostgreSQL path was tried only with version 18 in a container, and not behind a transaction-mode pooler.

If you build on it today, test your handlers on your own database, and make each one safe to repeat.

## What to read next

- [The decision record and the source](https://github.com/SpaceCorps/obop)
- [Self-hosting obop with Docker and PostgreSQL](/blog/self-hosting-obop-docker-postgresql/)
- [One command, three doors: CLI, REST and MCP](/blog/one-command-three-doors-cli-rest-mcp/)
- [Agent workflows in the documentation](/docs/agents/workflows/)
- [The roadmap](/roadmap/)
