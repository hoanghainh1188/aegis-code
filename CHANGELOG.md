# Changelog

## [0.20.1](https://github.com/hoanghainh1188/aegis-code/compare/v0.20.0...v0.20.1) (2026-12-17)


### Bug Fixes

* **deploy,security:** bound mTLS handshakes and keep listeners up on accept errors ([#867](https://github.com/hoanghainh1188/aegis-code/issues/867)) ([#886](https://github.com/hoanghainh1188/aegis-code/issues/886)) ([11441bf](https://github.com/hoanghainh1188/aegis-code/commit/11441bf4932ec2ce33b8420d4884d744bcf50094))
* **gate,security:** pin the git directory and keep .git read-only in the sandbox ([#902](https://github.com/hoanghainh1188/aegis-code/issues/902)) ([#922](https://github.com/hoanghainh1188/aegis-code/issues/922)) ([6355db5](https://github.com/hoanghainh1188/aegis-code/commit/6355db5ae1e045ea3a4f685c636d4df5ff81dedf))
* **gate:** give docker control calls a deadline and share one client helper ([#872](https://github.com/hoanghainh1188/aegis-code/issues/872)) ([#891](https://github.com/hoanghainh1188/aegis-code/issues/891)) ([b5fbd3c](https://github.com/hoanghainh1188/aegis-code/commit/b5fbd3c72b912f4ee4c8ac9ebe171bc80b6b275d))
* **gate:** keep the end of long test logs and fail when output was dropped ([#868](https://github.com/hoanghainh1188/aegis-code/issues/868)) ([#883](https://github.com/hoanghainh1188/aegis-code/issues/883)) ([de1c2c7](https://github.com/hoanghainh1188/aegis-code/commit/de1c2c7c9471e9fbe323741a217922efffd7c626))
* **gate:** label what the gate starts and sweep what gone processes left ([#873](https://github.com/hoanghainh1188/aegis-code/issues/873)) ([#892](https://github.com/hoanghainh1188/aegis-code/issues/892)) ([6d1a1a6](https://github.com/hoanghainh1188/aegis-code/commit/6d1a1a69e3519c614016dec92b85c14e097d8856))
* **lifecycle,security:** read tree files only inside the tree ([#903](https://github.com/hoanghainh1188/aegis-code/issues/903)) ([#923](https://github.com/hoanghainh1188/aegis-code/issues/923)) ([0991441](https://github.com/hoanghainh1188/aegis-code/commit/0991441d2b050e327bc8a4293e5dab8c86effd2c))
* **lifecycle:** accept apm and apm_anomaly in repo settings ([#899](https://github.com/hoanghainh1188/aegis-code/issues/899)) ([#900](https://github.com/hoanghainh1188/aegis-code/issues/900)) ([8a64a3f](https://github.com/hoanghainh1188/aegis-code/commit/8a64a3f6e45babe2c0552624d134913ea6f15b52))
* **lifecycle:** build the pre-flight sandbox as a job does and split the baseline gate ([#874](https://github.com/hoanghainh1188/aegis-code/issues/874)) ([#893](https://github.com/hoanghainh1188/aegis-code/issues/893)) ([2be875a](https://github.com/hoanghainh1188/aegis-code/commit/2be875a889c68cd2e04dc7c584f78fc11cd0616b))
* **lifecycle:** run blocking git off the async runtime and stop swallowing its errors ([#876](https://github.com/hoanghainh1188/aegis-code/issues/876)) ([#894](https://github.com/hoanghainh1188/aegis-code/issues/894)) ([4aec6bc](https://github.com/hoanghainh1188/aegis-code/commit/4aec6bc28a1ce7b638d4a83af0c1a86c48a745b9))
* **orchestrator:** cap MCP tool output that goes into the conversation ([#875](https://github.com/hoanghainh1188/aegis-code/issues/875)) ([#889](https://github.com/hoanghainh1188/aegis-code/issues/889)) ([0a7970d](https://github.com/hoanghainh1188/aegis-code/commit/0a7970d63fba1a822ee322db1a7b6c1ec644dfda))
* **pr:** bound forge answers, retry once when told to wait, and treat 429/5xx as transient on every forge ([#870](https://github.com/hoanghainh1188/aegis-code/issues/870)) ([#890](https://github.com/hoanghainh1188/aegis-code/issues/890)) ([d89f6a4](https://github.com/hoanghainh1188/aegis-code/commit/d89f6a41cace75dd574971e8f325df9061bb83a7))
* **pr:** read every page of GitHub and GitLab review notes, newest kept ([#869](https://github.com/hoanghainh1188/aegis-code/issues/869)) ([#888](https://github.com/hoanghainh1188/aegis-code/issues/888)) ([efb8fc3](https://github.com/hoanghainh1188/aegis-code/commit/efb8fc3a754bbe1e6bd098be72a0354a533b14cc))
* **security:** keep tokens out of forge, tracker and provider Debug output ([#871](https://github.com/hoanghainh1188/aegis-code/issues/871)) ([#887](https://github.com/hoanghainh1188/aegis-code/issues/887)) ([3ca0872](https://github.com/hoanghainh1188/aegis-code/commit/3ca08720c16501188b488e047e970fd1e56534ba))
* **server,security:** fail closed when issue_trust does not read ([#866](https://github.com/hoanghainh1188/aegis-code/issues/866)) ([#881](https://github.com/hoanghainh1188/aegis-code/issues/881)) ([87b63ca](https://github.com/hoanghainh1188/aegis-code/commit/87b63cacc23512ff452a304deb74f0aeddc57157))
* **server:** read repo settings one way and warn instead of silently defaulting; stop the EOL scan swallowing errors ([#878](https://github.com/hoanghainh1188/aegis-code/issues/878)) ([#896](https://github.com/hoanghainh1188/aegis-code/issues/896)) ([2528e15](https://github.com/hoanghainh1188/aegis-code/commit/2528e15aa26c6c22d0cf331f0fecef850ddce5d9))
* **store,security:** fail closed for unscoped RLS sessions and drop app.rls_strict ([#852](https://github.com/hoanghainh1188/aegis-code/issues/852)) ([#901](https://github.com/hoanghainh1188/aegis-code/issues/901)) ([644dbea](https://github.com/hoanghainh1188/aegis-code/commit/644dbea78ed6801a82441636257f69355ac64cc3))


### Performance Improvements

* **store:** read only the scope's jobs in kpi_records and fold stale ledgers in one query ([#877](https://github.com/hoanghainh1188/aegis-code/issues/877)) ([#895](https://github.com/hoanghainh1188/aegis-code/issues/895)) ([8794e46](https://github.com/hoanghainh1188/aegis-code/commit/8794e46fc34112b4dfbebdf5fb5f76ce8b8ae9c9))


### Code Refactoring

* **server:** describe each forge's webhook once and share one delivery path ([#879](https://github.com/hoanghainh1188/aegis-code/issues/879)) ([#897](https://github.com/hoanghainh1188/aegis-code/issues/897)) ([fd22ff6](https://github.com/hoanghainh1188/aegis-code/commit/fd22ff6d17b6965a2b6dd18ab33c7d7fe8b88e7b))
* **web:** split the connection page's run_checks and mask secrets in one place ([#880](https://github.com/hoanghainh1188/aegis-code/issues/880)) ([#898](https://github.com/hoanghainh1188/aegis-code/issues/898)) ([24a44de](https://github.com/hoanghainh1188/aegis-code/commit/24a44de511f977d338a8f5c69c82be1e4090e0d9))

## [0.20.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.19.0...v0.20.0) (2026-12-15)


### Features

* a deprecation job lists the base's deprecated calls and fixes them as one batch and PR ([#705](https://github.com/hoanghainh1188/aegis-code/issues/705), 2/3) ([#721](https://github.com/hoanghainh1188/aegis-code/issues/721)) ([b693bdd](https://github.com/hoanghainh1188/aegis-code/commit/b693bdd1a3669bc7abb3abf25ca9b47fbd55d2c4))
* a feature's parts meet on its integration branch, then open one PR ([#678](https://github.com/hoanghainh1188/aegis-code/issues/678), 2/2) ([#696](https://github.com/hoanghainh1188/aegis-code/issues/696)) ([dacb899](https://github.com/hoanghainh1188/aegis-code/commit/dacb8991ee15c3073cf4dc8d0243ccce7252aec9))
* a repo's deprecation batches run on its schedule, off hours, one at a time, new warnings only ([#705](https://github.com/hoanghainh1188/aegis-code/issues/705), 3/3) ([#722](https://github.com/hoanghainh1188/aegis-code/issues/722)) ([1bc8b0a](https://github.com/hoanghainh1188/aegis-code/commit/1bc8b0a19b8ef5493e9c8c6ecbe3d43160058bfe))
* a spike's report opens a GitHub issue, and /aegis fix there or the job page's button queues its fix ([#706](https://github.com/hoanghainh1188/aegis-code/issues/706), 3/3) ([#719](https://github.com/hoanghainh1188/aegis-code/issues/719)) ([a6d8f6b](https://github.com/hoanghainh1188/aegis-code/commit/a6d8f6b726e7af673b8dce269d21c2080c9091fb))
* a stacked part that changes or is merged queues a restack of the parts above it ([#702](https://github.com/hoanghainh1188/aegis-code/issues/702), 2/2) ([#731](https://github.com/hoanghainh1188/aegis-code/issues/731)) ([9b67244](https://github.com/hoanghainh1188/aegis-code/commit/9b67244c17078548bcffac4375e5b45d12088e0d))
* a weekly pilot report on the dashboard, from the API and from `aegis report` ([#700](https://github.com/hoanghainh1188/aegis-code/issues/700)) ([#713](https://github.com/hoanghainh1188/aegis-code/issues/713)) ([d70378a](https://github.com/hoanghainh1188/aegis-code/commit/d70378a81dc21c8dd47f8c3d7b686c4f29014731))
* acceptance-test mode and proposed dependencies in the gate ([#676](https://github.com/hoanghainh1188/aegis-code/issues/676)) ([#691](https://github.com/hoanghainh1188/aegis-code/issues/691)) ([571c050](https://github.com/hoanghainh1188/aegis-code/commit/571c050bd91d7fff53ec5623cba34a360418f0c2))
* add the opentofu and helm profiles ([#758](https://github.com/hoanghainh1188/aegis-code/issues/758)) ([#788](https://github.com/hoanghainh1188/aegis-code/issues/788)) ([0f4bf15](https://github.com/hoanghainh1188/aegis-code/commit/0f4bf154874e6be5c7da3154f53d50154d51fe50))
* alert on EOL runtimes and frameworks and queue CVE-lane upgrades ([#707](https://github.com/hoanghainh1188/aegis-code/issues/707)) ([#730](https://github.com/hoanghainh1188/aegis-code/issues/730)) ([80e97c7](https://github.com/hoanghainh1188/aegis-code/commit/80e97c7fde8b7ebea7d955092708a99ca6d9972d))
* an approved feature's sub-jobs run as stacked PRs ([#678](https://github.com/hoanghainh1188/aegis-code/issues/678), 1/2) ([#695](https://github.com/hoanghainh1188/aegis-code/issues/695)) ([5e2e392](https://github.com/hoanghainh1188/aegis-code/commit/5e2e3921b3ba58f6cf8da80651a1f209c4ec8203))
* APM error counts per type, the newest release, and error spikes against a baseline ([#706](https://github.com/hoanghainh1188/aegis-code/issues/706), 1/3) ([#717](https://github.com/hoanghainh1188/aegis-code/issues/717)) ([6b9f767](https://github.com/hoanghainh1188/aegis-code/commit/6b9f767a79e7e2733da18fa8cc887072e318125e))
* checkpoint jobs after each model call and resume them on any worker ([#662](https://github.com/hoanghainh1188/aegis-code/issues/662)) ([#681](https://github.com/hoanghainh1188/aegis-code/issues/681)) ([e795e80](https://github.com/hoanghainh1188/aegis-code/commit/e795e802bdbca8602ed9dc272ea41f40f4460fdd))
* CloudWatch Logs as an APM source, read through Logs Insights ([#704](https://github.com/hoanghainh1188/aegis-code/issues/704)) ([#716](https://github.com/hoanghainh1188/aegis-code/issues/716)) ([13fd2f9](https://github.com/hoanghainh1188/aegis-code/commit/13fd2f94647a2ca2918a8085ab52a9bed39d5a2d))
* curate recalled memories: staleness, near-duplicates and "Mark obsolete" ([#658](https://github.com/hoanghainh1188/aegis-code/issues/658)) ([#668](https://github.com/hoanghainh1188/aegis-code/issues/668)) ([3af090b](https://github.com/hoanghainh1188/aegis-code/commit/3af090b820bea17c3205b69e667e35bd781a3dcf))
* dbt test output format for the gate repro step ([#737](https://github.com/hoanghainh1188/aegis-code/issues/737)) ([#739](https://github.com/hoanghainh1188/aegis-code/issues/739)) ([c17570f](https://github.com/hoanghainh1188/aegis-code/commit/c17570fccf0faf2aad7459ce08918e1eef8be759))
* **deploy:** run the worker's dind without privileged under Sysbox ([#860](https://github.com/hoanghainh1188/aegis-code/issues/860)) ([#861](https://github.com/hoanghainh1188/aegis-code/issues/861)) ([73c38d7](https://github.com/hoanghainh1188/aegis-code/commit/73c38d7430cd7ff48ff76739a652cada880012e2))
* each language profile lists its deprecation warnings, read into one per call ([#705](https://github.com/hoanghainh1188/aegis-code/issues/705), 1/3) ([#720](https://github.com/hoanghainh1188/aegis-code/issues/720)) ([1a14e56](https://github.com/hoanghainh1188/aegis-code/commit/1a14e56e385b2c1b00e6fb95cabac89cca7b1ef5))
* error spikes from the APM source become diagnosis jobs, deduped and capped per day ([#706](https://github.com/hoanghainh1188/aegis-code/issues/706), 2/3) ([#718](https://github.com/hoanghainh1188/aegis-code/issues/718)) ([fe3fd08](https://github.com/hoanghainh1188/aegis-code/commit/fe3fd081855bfa088fe41d68cf0456210ee29e3a))
* feature budget and plan approval from the forge and dashboard ([#675](https://github.com/hoanghainh1188/aegis-code/issues/675), 2/2) ([#690](https://github.com/hoanghainh1188/aegis-code/issues/690)) ([de80533](https://github.com/hoanghainh1188/aegis-code/commit/de8053392423d2030a3665e7578278c6e1944bd6))
* feature kind, awaiting approval and DAG sub-jobs in the store ([#675](https://github.com/hoanghainh1188/aegis-code/issues/675), 1/2) ([#689](https://github.com/hoanghainh1188/aegis-code/issues/689)) ([9b3846c](https://github.com/hoanghainh1188/aegis-code/commit/9b3846cfff9cfc0d224ac3e3162a2604ebdb1dd0))
* fetch a dbt project's packages with dbt deps ([#777](https://github.com/hoanghainh1188/aegis-code/issues/777)) ([#783](https://github.com/hoanghainh1188/aegis-code/issues/783)) ([571ee37](https://github.com/hoanghainh1188/aegis-code/commit/571ee370512050a178e95ace47998305a1a42620))
* **gate,pr:** list the changed files no test reaches in an upgrade PR ([#756](https://github.com/hoanghainh1188/aegis-code/issues/756)) ([#816](https://github.com/hoanghainh1188/aegis-code/issues/816)) ([43e534b](https://github.com/hoanghainh1188/aegis-code/commit/43e534be7c14a40584ebcafe01683512c4e6b4b1))
* **gate:** OpenTofu provider mirror and plugin cache for the fetch and gate ([#760](https://github.com/hoanghainh1188/aegis-code/issues/760)) ([#820](https://github.com/hoanghainh1188/aegis-code/issues/820)) ([7daf531](https://github.com/hoanghainh1188/aegis-code/commit/7daf5319bb59d696222184e8bc89d38d8b3f276b))
* **gate:** plan OpenTofu against a gate-side state outside the worktree ([#745](https://github.com/hoanghainh1188/aegis-code/issues/745)) ([#807](https://github.com/hoanghainh1188/aegis-code/issues/807)) ([668c82e](https://github.com/hoanghainh1188/aegis-code/commit/668c82e43858817dbc555d1fa5a3fefd9815d1ed))
* **gate:** upgrade test mode, the pre-pass's failure stands for the reproduction ([#755](https://github.com/hoanghainh1188/aegis-code/issues/755)) ([#811](https://github.com/hoanghainh1188/aegis-code/issues/811)) ([687c2eb](https://github.com/hoanghainh1188/aegis-code/commit/687c2eb124a7a36516a4c23585380f3d030d65d8))
* give each job an execution pod from a pool, kept across worker failover ([#665](https://github.com/hoanghainh1188/aegis-code/issues/665), 2/2) ([#686](https://github.com/hoanghainh1188/aegis-code/issues/686)) ([047c2e2](https://github.com/hoanghainh1188/aegis-code/commit/047c2e296d2f94ac9a26c09da287da50261d9fd5))
* grade a shadow job as the PR it would have opened, and show the rate ([#699](https://github.com/hoanghainh1188/aegis-code/issues/699), 2/3) ([#709](https://github.com/hoanghainh1188/aegis-code/issues/709)) ([a420656](https://github.com/hoanghainh1188/aegis-code/commit/a4206560a2c701c7678edbca586ce9d46c2ccf8e))
* **infra:** sandbox images for the OpenTofu and Helm profiles ([#759](https://github.com/hoanghainh1188/aegis-code/issues/759)) ([#819](https://github.com/hoanghainh1188/aegis-code/issues/819)) ([fe3904e](https://github.com/hoanghainh1188/aegis-code/commit/fe3904eb1ab2de01b83d170991ee69a7c93e6e39))
* keep an approved feature's design as a business rule once merged ([#677](https://github.com/hoanghainh1188/aegis-code/issues/677), 3/3) ([#694](https://github.com/hoanghainh1188/aegis-code/issues/694)) ([948883c](https://github.com/hoanghainh1188/aegis-code/commit/948883cf051c06ffb7872bbbaaaf48c3b7486bd3))
* keep the repo's caches in an S3 remote build cache ([#665](https://github.com/hoanghainh1188/aegis-code/issues/665), 1/2) ([#685](https://github.com/hoanghainh1188/aegis-code/issues/685)) ([62fc24c](https://github.com/hoanghainh1188/aegis-code/commit/62fc24cb2d8085ce031b15de5908632f6a89a5c7))
* learn pitfalls and diagnoses from forge webhooks ([#657](https://github.com/hoanghainh1188/aegis-code/issues/657), 2/2) ([#688](https://github.com/hoanghainh1188/aegis-code/issues/688)) ([6b85e61](https://github.com/hoanghainh1188/aegis-code/commit/6b85e619671f0111fd4f7da746ed5e142074302b))
* learn pitfalls from rejected PRs and confirmed diagnoses ([#657](https://github.com/hoanghainh1188/aegis-code/issues/657), 1/2) ([#687](https://github.com/hoanghainh1188/aegis-code/issues/687)) ([1b20eef](https://github.com/hoanghainh1188/aegis-code/commit/1b20eef51176a87dc791fd05afd612c597582cf9))
* let the agent delete a file it created in the job ([#785](https://github.com/hoanghainh1188/aegis-code/issues/785)) ([3ec6a12](https://github.com/hoanghainh1188/aegis-code/commit/3ec6a1214a5c589a662b60cee2c8f25ec33bc222))
* open a shadow job's PR from its patch, without the agent ([#699](https://github.com/hoanghainh1188/aegis-code/issues/699), 3/3) ([#712](https://github.com/hoanghainh1188/aegis-code/issues/712)) ([e2f6b5a](https://github.com/hoanghainh1188/aegis-code/commit/e2f6b5a3fd6dd82e8945b76b6ed01a552cea19c9))
* **orchestrator,gate:** upgrade job mode with an approved pre-pass and UpgradeMajor ([#753](https://github.com/hoanghainh1188/aegis-code/issues/753)) ([#808](https://github.com/hoanghainh1188/aegis-code/issues/808)) ([0ab6581](https://github.com/hoanghainh1188/aegis-code/commit/0ab6581ff2cf7065fa690e3f1f8750a32280b814))
* **orchestrator:** Maven parent/property and Cargo major bumps for upgrade recipes ([#754](https://github.com/hoanghainh1188/aegis-code/issues/754)) ([#810](https://github.com/hoanghainh1188/aegis-code/issues/810)) ([2c6e4d6](https://github.com/hoanghainh1188/aegis-code/commit/2c6e4d6529a24ab2302a0c14aba3ae6e0b63c1ae))
* protect and redact Airflow connection and variable exports ([#784](https://github.com/hoanghainh1188/aegis-code/issues/784)) ([2a04a80](https://github.com/hoanghainh1188/aegis-code/commit/2a04a80ffbc30dec8962db60d8d84f3297b9951c))
* record dbt marts on the base and block silent value changes ([#763](https://github.com/hoanghainh1188/aegis-code/issues/763)) ([#774](https://github.com/hoanghainh1188/aegis-code/issues/774)) ([d2063e0](https://github.com/hoanghainh1188/aegis-code/commit/d2063e0ce45970941437ed000dc1f3d08ad449ed))
* record the reproduction test's files in the ledger ([#746](https://github.com/hoanghainh1188/aegis-code/issues/746)) ([#751](https://github.com/hoanghainh1188/aegis-code/issues/751)) ([da3e68f](https://github.com/hoanghainh1188/aegis-code/commit/da3e68f57279ff7502a361dd569e9c6f5c515234))
* reproduce a policy finding by its Checkov check id ([#746](https://github.com/hoanghainh1188/aegis-code/issues/746)) ([#787](https://github.com/hoanghainh1188/aegis-code/issues/787)) ([5b3e06e](https://github.com/hoanghainh1188/aegis-code/commit/5b3e06ea8258a8debf6f94a9fefd5fdafbbe0c1a))
* resolve feature integration_pr merge conflicts in a single bounded agent pass ([#701](https://github.com/hoanghainh1188/aegis-code/issues/701)) ([#723](https://github.com/hoanghainh1188/aegis-code/issues/723)) ([80a80b1](https://github.com/hoanghainh1188/aegis-code/commit/80a80b1aa6ea35c2cc79ba6dc16a06f9290da3fb))
* revise a feature's plan, and approve it with a delivery mode ([#677](https://github.com/hoanghainh1188/aegis-code/issues/677), 2/3) ([#693](https://github.com/hoanghainh1188/aegis-code/issues/693)) ([9a6d3f8](https://github.com/hoanghainh1188/aegis-code/commit/9a6d3f88c4a2bae344b79084986cebdb634b4e06))
* run a job's containers on a remote execution host ([#664](https://github.com/hoanghainh1188/aegis-code/issues/664), 2/2) ([#684](https://github.com/hoanghainh1188/aegis-code/issues/684)) ([9c2a53b](https://github.com/hoanghainh1188/aegis-code/commit/9c2a53b4d2e001d189127293c3aa8e06bb1e321d))
* run dbt projects in the gate's sandbox with its own profile ([#764](https://github.com/hoanghainh1188/aegis-code/issues/764)) ([#779](https://github.com/hoanghainh1188/aegis-code/issues/779)) ([f48450c](https://github.com/hoanghainh1188/aegis-code/commit/f48450c30956d37c56ec5ac331326426a203546f))
* run tests and the data-contract check on the gate's dbt profile ([#776](https://github.com/hoanghainh1188/aegis-code/issues/776)) ([#780](https://github.com/hoanghainh1188/aegis-code/issues/780)) ([4d7d3e3](https://github.com/hoanghainh1188/aegis-code/commit/4d7d3e375968beb872b94762781f190e0c455abc))
* send dbt tickets whose base fails on data to diagnosis ([#762](https://github.com/hoanghainh1188/aegis-code/issues/762)) ([#770](https://github.com/hoanghainh1188/aegis-code/issues/770)) ([8107f54](https://github.com/hoanghainh1188/aegis-code/commit/8107f54c3a68d49015c25dfefff1edbeda70381e))
* serve the ACI and the Docker proxy over mutual TLS ([#664](https://github.com/hoanghainh1188/aegis-code/issues/664), 1/2) ([#683](https://github.com/hoanghainh1188/aegis-code/issues/683)) ([222efaf](https://github.com/hoanghainh1188/aegis-code/commit/222efaffdf94cd526a537b3f433293ec39850a5a))
* **server,store:** upgrade campaigns roll a library's release out to its consumer repos ([#757](https://github.com/hoanghainh1188/aegis-code/issues/757)) ([#817](https://github.com/hoanghainh1188/aegis-code/issues/817)) ([963c309](https://github.com/hoanghainh1188/aegis-code/commit/963c309ce179e25c78161c6d3a5585fb83c335e9))
* **server:** bound the in-memory API rate limiters ([#824](https://github.com/hoanghainh1188/aegis-code/issues/824)) ([#837](https://github.com/hoanghainh1188/aegis-code/issues/837)) ([b432afe](https://github.com/hoanghainh1188/aegis-code/commit/b432afe85353c9607cbdf3f2ca5886b6e97d4cf3))
* **server:** start upgrade jobs from a tracker label naming the recipe ([#815](https://github.com/hoanghainh1188/aegis-code/issues/815)) ([#818](https://github.com/hoanghainh1188/aegis-code/issues/818)) ([e8b6406](https://github.com/hoanghainh1188/aegis-code/commit/e8b64060bcb4410a95cb5e0b4f682deed162687f))
* **server:** start upgrade jobs from an approved major EOL proposal ([#809](https://github.com/hoanghainh1188/aegis-code/issues/809)) ([#814](https://github.com/hoanghainh1188/aegis-code/issues/814)) ([d51ca4c](https://github.com/hoanghainh1188/aegis-code/commit/d51ca4c35b11a186c8f4013678ef0f42e9a364da))
* shadow mode, so a pilot repo's jobs run to the gate and write nothing ([#699](https://github.com/hoanghainh1188/aegis-code/issues/699), 1/3) ([#708](https://github.com/hoanghainh1188/aegis-code/issues/708)) ([1e03ccc](https://github.com/hoanghainh1188/aegis-code/commit/1e03ccc7aca1038008d1b571c51a13b67e09c7f5))
* stacked feature PRs are rebased onto the part below when it changes or is merged ([#702](https://github.com/hoanghainh1188/aegis-code/issues/702), 1/2) ([#729](https://github.com/hoanghainh1188/aegis-code/issues/729)) ([b76dd10](https://github.com/hoanghainh1188/aegis-code/commit/b76dd101bac4fb852f3c9b281b1c1d691250a98c))
* **store,server:** configure the PostgreSQL pool from [database] in server.toml ([#835](https://github.com/hoanghainh1188/aegis-code/issues/835)) ([57c853c](https://github.com/hoanghainh1188/aegis-code/commit/57c853c7ed447f4fc3908bc443d69ae54b0a2a20)), refs [#823](https://github.com/hoanghainh1188/aegis-code/issues/823)
* **store,server:** hold web and API requests to their user's tenants with RLS ([#847](https://github.com/hoanghainh1188/aegis-code/issues/847)) ([#850](https://github.com/hoanghainh1188/aegis-code/issues/850)) ([e8a1b9b](https://github.com/hoanghainh1188/aegis-code/commit/e8a1b9bfda52656ddfa92dc64a87ae7e267bfb7d))
* **store,server:** run every connection under RLS with an explicit system scope ([#849](https://github.com/hoanghainh1188/aegis-code/issues/849)) ([#853](https://github.com/hoanghainh1188/aegis-code/issues/853)) ([94aa3eb](https://github.com/hoanghainh1188/aegis-code/commit/94aa3ebcd66e9678409e7970dc00e2ebc867dfee))
* **store:** hold tenant transactions to PostgreSQL Row-Level Security ([#832](https://github.com/hoanghainh1188/aegis-code/issues/832)) ([#846](https://github.com/hoanghainh1188/aegis-code/issues/846)) ([64fb445](https://github.com/hoanghainh1188/aegis-code/commit/64fb44505e38f15f99e25c4970b31f05d33c1ed7))
* **store:** hold the tables reached through a job to their tenant with RLS ([#848](https://github.com/hoanghainh1188/aegis-code/issues/848)) ([#851](https://github.com/hoanghainh1188/aegis-code/issues/851)) ([ae739f0](https://github.com/hoanghainh1188/aegis-code/commit/ae739f03b7fa69ad8e3839a16b0c822bff4d93e2))
* **store:** lock job claims per tenant instead of instance-wide ([#836](https://github.com/hoanghainh1188/aegis-code/issues/836)) ([5433312](https://github.com/hoanghainh1188/aegis-code/commit/543331290992bccab0456dd72d168ee9502ffc43)), refs [#830](https://github.com/hoanghainh1188/aegis-code/issues/830)
* sync runbooks and business rules from the repo's main branch ([#660](https://github.com/hoanghainh1188/aegis-code/issues/660)) ([#666](https://github.com/hoanghainh1188/aegis-code/issues/666)) ([fcb941e](https://github.com/hoanghainh1188/aegis-code/commit/fcb941e5e573c03f058826cf3fd33544dd6e6ad7))
* the feature lane's Architect phase posts a plan for approval ([#677](https://github.com/hoanghainh1188/aegis-code/issues/677), 1/3) ([#692](https://github.com/hoanghainh1188/aegis-code/issues/692)) ([20c7e64](https://github.com/hoanghainh1188/aegis-code/commit/20c7e640faa145bf8f298f6a863d7f164400c1aa))
* treat dbt data tests as tests in the gate ([#761](https://github.com/hoanghainh1188/aegis-code/issues/761)) ([#769](https://github.com/hoanghainh1188/aegis-code/issues/769)) ([f572e4b](https://github.com/hoanghainh1188/aegis-code/commit/f572e4bd8c8e0f70a87084d838e608c7e6138136))
* **web:** adopt the Bright Blue Base tokens and self-hosted fonts ([#789](https://github.com/hoanghainh1188/aegis-code/issues/789)) ([#790](https://github.com/hoanghainh1188/aegis-code/issues/790)) ([dd68231](https://github.com/hoanghainh1188/aegis-code/commit/dd682319e4cdf1ca7e02ad0128cb122f2bb02243))
* **web:** buttons, inputs and focus ring on Bright Blue Base ([#791](https://github.com/hoanghainh1188/aegis-code/issues/791)) ([#792](https://github.com/hoanghainh1188/aegis-code/issues/792)) ([ecb2f7d](https://github.com/hoanghainh1188/aegis-code/commit/ecb2f7df15984c7ac508b230bba96732f0c46280))
* **web:** headings, status badges, cards and hairline rules on Bright Blue Base ([#793](https://github.com/hoanghainh1188/aegis-code/issues/793)) ([#794](https://github.com/hoanghainh1188/aegis-code/issues/794)) ([aa33886](https://github.com/hoanghainh1188/aegis-code/commit/aa33886f170773c98ef5dd662a9e18dd7442a6ba))
* **web:** spacing scale, hit targets, motion, chart colours and empty states on Bright Blue Base ([#795](https://github.com/hoanghainh1188/aegis-code/issues/795)) ([#796](https://github.com/hoanghainh1188/aegis-code/issues/796)) ([0f798a5](https://github.com/hoanghainh1188/aegis-code/commit/0f798a5b527bb9e07feb1944bad79a3b8abcfd61))


### Bug Fixes

* Azure DevOps counts a writer reached through groups inside Contributors ([#703](https://github.com/hoanghainh1188/aegis-code/issues/703)) ([#715](https://github.com/hoanghainh1188/aegis-code/issues/715)) ([0a74dc0](https://github.com/hoanghainh1188/aegis-code/commit/0a74dc07737ba70a5c930fdcb747b5fe5c847312))
* bump curve25519-dalek to 5.1.0 for RUSTSEC-2026-0620 and replace yanked pin-project-lite ([#728](https://github.com/hoanghainh1188/aegis-code/issues/728)) ([ad48a48](https://github.com/hoanghainh1188/aegis-code/commit/ad48a48acb1e1e8ff74db2f27aa56a40bd731ad0))
* give gate commands a short TMPDIR ([#743](https://github.com/hoanghainh1188/aegis-code/issues/743)) ([#747](https://github.com/hoanghainh1188/aegis-code/issues/747)) ([15c8138](https://github.com/hoanghainh1188/aegis-code/commit/15c8138bcbf4685cd756c72708b363bc76e9d4f0))
* **lifecycle:** write the remote docker wrapper from a sh child so its exec cannot hit ETXTBSY ([#803](https://github.com/hoanghainh1188/aegis-code/issues/803)) ([#804](https://github.com/hoanghainh1188/aegis-code/issues/804)) ([2e3d8b2](https://github.com/hoanghainh1188/aegis-code/commit/2e3d8b2b78500d7847f7bc6c7f30c89417e69d34))
* require a Go patch to build when no package builds on the base ([#786](https://github.com/hoanghainh1188/aegis-code/issues/786)) ([0ced4a5](https://github.com/hoanghainh1188/aegis-code/commit/0ced4a537bca5a69e6030fdf1b1215fffde7fd45))
* require the whole test command to pass when no test runs on the base ([#765](https://github.com/hoanghainh1188/aegis-code/issues/765)) ([#767](https://github.com/hoanghainh1188/aegis-code/issues/767)) ([18b109a](https://github.com/hoanghainh1188/aegis-code/commit/18b109a5a6ad4b8de0b70ccc4b87ca6a30ba8688))
* run gate commands with tool telemetry off ([#738](https://github.com/hoanghainh1188/aegis-code/issues/738)) ([#740](https://github.com/hoanghainh1188/aegis-code/issues/740)) ([8154796](https://github.com/hoanghainh1188/aegis-code/commit/81547961e142edc7daeb40fb1b701bbbc364f4cb))
* the pilot report shows an empty period's cost as $0.00 and MTTR as the AMS page does ([#700](https://github.com/hoanghainh1188/aegis-code/issues/700)) ([#714](https://github.com/hoanghainh1188/aegis-code/issues/714)) ([a2638e6](https://github.com/hoanghainh1188/aegis-code/commit/a2638e69b742f9678892e49cd5b018ce89b998c5))
* try a start again when the program is busy (ETXTBSY) ([#748](https://github.com/hoanghainh1188/aegis-code/issues/748)) ([#750](https://github.com/hoanghainh1188/aegis-code/issues/750)) ([5558b37](https://github.com/hoanghainh1188/aegis-code/commit/5558b3713c68222258df6b140be993fa25166df5))
* **web:** fit the KPI tables on a laptop screen and keep short values on one line ([#798](https://github.com/hoanghainh1188/aegis-code/issues/798)) ([#802](https://github.com/hoanghainh1188/aegis-code/issues/802)) ([d4cd8d7](https://github.com/hoanghainh1188/aegis-code/commit/d4cd8d7fdc59304cd57439b76a1ff4d81ed1cf1a))
* **web:** one primary job button, a shorter mobile masthead and no space before the budget note's full stop ([#799](https://github.com/hoanghainh1188/aegis-code/issues/799)) ([#801](https://github.com/hoanghainh1188/aegis-code/issues/801)) ([9b6fe5c](https://github.com/hoanghainh1188/aegis-code/commit/9b6fe5c33b158a40e28426f250af2c024f298b52))
* **web:** put the "·" in the jobs table's PR cell only between two links ([#805](https://github.com/hoanghainh1188/aegis-code/issues/805)) ([#806](https://github.com/hoanghainh1188/aegis-code/issues/806)) ([ffe20cf](https://github.com/hoanghainh1188/aegis-code/commit/ffe20cf6c998b1f35885008ad0f9334689e08715))
* **web:** translate statuses, outcomes and code-side labels on the dashboard pages ([#797](https://github.com/hoanghainh1188/aegis-code/issues/797)) ([#800](https://github.com/hoanghainh1188/aegis-code/issues/800)) ([80f409d](https://github.com/hoanghainh1188/aegis-code/commit/80f409d7da007678218d37b82d14df78033e985c))


### Performance Improvements

* **store:** evaluate the tenants once per query in RLS policies ([#855](https://github.com/hoanghainh1188/aegis-code/issues/855)) ([#858](https://github.com/hoanghainh1188/aegis-code/issues/858)) ([e497921](https://github.com/hoanghainh1188/aegis-code/commit/e49792198a66bf5745fb8a9fd116c5232970e2d4))
* **store:** search memory vectors among the repo's candidates first ([#854](https://github.com/hoanghainh1188/aegis-code/issues/854)) ([#857](https://github.com/hoanghainh1188/aegis-code/issues/857)) ([501b458](https://github.com/hoanghainh1188/aegis-code/commit/501b458159e0bd2abd91ce12126459ea022fca4f))


### Code Refactoring

* **gate:** run sandbox containers through a SandboxBackend trait ([#834](https://github.com/hoanghainh1188/aegis-code/issues/834)) ([#859](https://github.com/hoanghainh1188/aegis-code/issues/859)) ([fe1b81c](https://github.com/hoanghainh1188/aegis-code/commit/fe1b81ccc090796df0eda9ab1087bbe28190440f))
* **lifecycle:** split drive() into DriveLoop steps ([#827](https://github.com/hoanghainh1188/aegis-code/issues/827)) ([#838](https://github.com/hoanghainh1188/aegis-code/issues/838)) ([ace6a72](https://github.com/hoanghainh1188/aegis-code/commit/ace6a72fd9fc990f9f3c43f3be32d4e0634fd93e))
* **pr,web:** move translations to TOML catalogs ([#828](https://github.com/hoanghainh1188/aegis-code/issues/828)) ([#843](https://github.com/hoanghainh1188/aegis-code/issues/843)) ([b86a8cc](https://github.com/hoanghainh1188/aegis-code/commit/b86a8cc34f1862e85cc5eb43e24ed10d9f87d812))
* reach a job's workspace through an ExecutionEnv boundary ([#663](https://github.com/hoanghainh1188/aegis-code/issues/663)) ([#682](https://github.com/hoanghainh1188/aegis-code/issues/682)) ([aeecf7f](https://github.com/hoanghainh1188/aegis-code/commit/aeecf7f793309aa13cbb9e47bf3b865f1495d298))
* **server:** run each job through a JobLane ([#833](https://github.com/hoanghainh1188/aegis-code/issues/833)) ([#839](https://github.com/hoanghainh1188/aegis-code/issues/839)) ([04fc130](https://github.com/hoanghainh1188/aegis-code/commit/04fc1308af1eef097018aef41754ab76d4d0225f))
* **server:** split aegis-app and aegis-web out of aegis-server ([#831](https://github.com/hoanghainh1188/aegis-code/issues/831)) ([#845](https://github.com/hoanghainh1188/aegis-code/issues/845)) ([4f45b7c](https://github.com/hoanghainh1188/aegis-code/commit/4f45b7cc93d308cd440c683074dfb62c1614df1f))
* **server:** split webhook events by forge and deliver() into steps ([#826](https://github.com/hoanghainh1188/aegis-code/issues/826)) ([#841](https://github.com/hoanghainh1188/aegis-code/issues/841)) ([7ac0304](https://github.com/hoanghainh1188/aegis-code/commit/7ac03049ac0086f1f9d7bffbae3e7a2e11b14189))
* **server:** tell job ends through a CompositeNotifier ([#825](https://github.com/hoanghainh1188/aegis-code/issues/825)) ([#840](https://github.com/hoanghainh1188/aegis-code/issues/840)) ([d5c3bae](https://github.com/hoanghainh1188/aegis-code/commit/d5c3bae29d04b8b0bfec1c7adefa8f4d65553024))
* **tests:** one integration test binary per crate ([#812](https://github.com/hoanghainh1188/aegis-code/issues/812)) ([#813](https://github.com/hoanghainh1188/aegis-code/issues/813)) ([fefdcd4](https://github.com/hoanghainh1188/aegis-code/commit/fefdcd4d30b8bb658a432fb57209a36d20a3254f))


### Documentation

* accept ADR 0020, 0021 and 0022 and amend ADR 0011 ([#735](https://github.com/hoanghainh1188/aegis-code/issues/735)) ([#752](https://github.com/hoanghainh1188/aegis-code/issues/752)) ([9004019](https://github.com/hoanghainh1188/aegis-code/commit/9004019d475c08f72094ebb0d45f1b68fe4c98e3))
* add ADR 0019 for Spec-Driven Hierarchical Feature Lane ([#680](https://github.com/hoanghainh1188/aegis-code/issues/680)) ([893c80c](https://github.com/hoanghainh1188/aegis-code/commit/893c80c5995e95ea388f69d27f764e8d85ce59b5))
* add IaC maintenance measurement report and ADR 0021 ([#725](https://github.com/hoanghainh1188/aegis-code/issues/725)) ([#733](https://github.com/hoanghainh1188/aegis-code/issues/733)) ([cfa87a5](https://github.com/hoanghainh1188/aegis-code/commit/cfa87a59cae35b59425ebfb8aba6ad51a9ed7ba6))
* add upgrade lane measurement report and ADR 0020 ([#724](https://github.com/hoanghainh1188/aegis-code/issues/724)) ([#732](https://github.com/hoanghainh1188/aegis-code/issues/732)) ([5c8d92b](https://github.com/hoanghainh1188/aegis-code/commit/5c8d92bc43ad767f3de23519b15df1e4ed1fcb31))
* **adr:** accept ADR 0023 on sandbox backends and Kubernetes pods ([#864](https://github.com/hoanghainh1188/aegis-code/issues/864)) ([#865](https://github.com/hoanghainh1188/aegis-code/issues/865)) ([a05e364](https://github.com/hoanghainh1188/aegis-code/commit/a05e36435d442e3ea33217bdea589f32582bdfa9))
* data pipeline (dbt, Airflow) measurement report and ADR 0022 ([#726](https://github.com/hoanghainh1188/aegis-code/issues/726)) ([#734](https://github.com/hoanghainh1188/aegis-code/issues/734)) ([dbacc3e](https://github.com/hoanghainh1188/aegis-code/commit/dbacc3ea013a55ca3fb39563bea157b5a66c8434))
* document Bitbucket and Azure DevOps forges ([#670](https://github.com/hoanghainh1188/aegis-code/issues/670)) ([220daf6](https://github.com/hoanghainh1188/aegis-code/commit/220daf61488b2cc50474e75b70034519dcb461cc))
* document hybrid and semantic memory recall ([#672](https://github.com/hoanghainh1188/aegis-code/issues/672)) ([34d93d2](https://github.com/hoanghainh1188/aegis-code/commit/34d93d2d6d37681e044c27512618cb4908bcedd4))
* document polyglot monorepo, Kotlin profile, and dashboard locales ([#671](https://github.com/hoanghainh1188/aegis-code/issues/671)) ([b712e3a](https://github.com/hoanghainh1188/aegis-code/commit/b712e3a3b0389949b3a2736556abab72a21b2c2a))
* document web preflight onboarding, presets, and bundle SBOMs ([#673](https://github.com/hoanghainh1188/aegis-code/issues/673)) ([dbb7b75](https://github.com/hoanghainh1188/aegis-code/commit/dbb7b75465955e610d76682775a5f878fdf5dc20))
* **eval:** measure vector memory recall latency and recall at 100k ([#829](https://github.com/hoanghainh1188/aegis-code/issues/829)) ([#856](https://github.com/hoanghainh1188/aegis-code/issues/856)) ([eb2cb98](https://github.com/hoanghainh1188/aegis-code/commit/eb2cb9836616258e0012ffb60e356fe93ed9a8e4))
* live-model run of the upgrade lane ([#735](https://github.com/hoanghainh1188/aegis-code/issues/735)) ([#741](https://github.com/hoanghainh1188/aegis-code/issues/741)) ([78a06fa](https://github.com/hoanghainh1188/aegis-code/commit/78a06fab59f8f65f1df39c13692926ebc1d2482f))
* measure dbt repos with the live model in the sandbox ([#766](https://github.com/hoanghainh1188/aegis-code/issues/766)) ([#782](https://github.com/hoanghainh1188/aegis-code/issues/782)) ([87b3d9d](https://github.com/hoanghainh1188/aegis-code/commit/87b3d9d35e19e0adb22747e9cd22ac62ce61b5c1))
* sync documentation index, README overview, and security controls ([#674](https://github.com/hoanghainh1188/aegis-code/issues/674)) ([4af9d7b](https://github.com/hoanghainh1188/aegis-code/commit/4af9d7bcb3c443799aa74d589c8098b62c67166e))
* sync README and Platform Topology with 18 crates, Feature Lane, remote execution, and shadow mode ([#711](https://github.com/hoanghainh1188/aegis-code/issues/711)) ([8cf9dbb](https://github.com/hoanghainh1188/aegis-code/commit/8cf9dbbbee1e03297e3504cbfaaaecd5ecbfec62))

## [0.19.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.18.0...v0.19.0) (2026-11-24)


### Features

* accept Azure DevOps project and repo names with spaces ([#641](https://github.com/hoanghainh1188/aegis-code/issues/641)) ([#645](https://github.com/hoanghainh1188/aegis-code/issues/645)) ([05ae965](https://github.com/hoanghainh1188/aegis-code/commit/05ae965a40ab5e7bc322c27c3be2970d4f3e3889))
* add the Azure DevOps forge with review rounds from its service hooks ([#636](https://github.com/hoanghainh1188/aegis-code/issues/636)) ([#640](https://github.com/hoanghainh1188/aegis-code/issues/640)) ([99a8fd2](https://github.com/hoanghainh1188/aegis-code/commit/99a8fd2f441e8939748a02437991bd5aa26d6dfa))
* add the Bitbucket Cloud forge with review rounds from its webhook ([#634](https://github.com/hoanghainh1188/aegis-code/issues/634)) ([#637](https://github.com/hoanghainh1188/aegis-code/issues/637)) ([73be680](https://github.com/hoanghainh1188/aegis-code/commit/73be6807696edda8279ddd4664a9e5a33bc655f7))
* add the Bitbucket Data Center forge with review rounds from its webhook ([#635](https://github.com/hoanghainh1188/aegis-code/issues/635)) ([#639](https://github.com/hoanghainh1188/aegis-code/issues/639)) ([565cf94](https://github.com/hoanghainh1188/aegis-code/commit/565cf94376a1590d1e9e424a87b2b5cc3d180808))
* check Azure DevOps writers by their effective permissions on the repo ([#646](https://github.com/hoanghainh1188/aegis-code/issues/646)) ([bc4f89b](https://github.com/hoanghainh1188/aegis-code/commit/bc4f89bfeeb56640df7965089e1a8ad0a3c94927))
* recall repo memories by meaning with an optional pgvector channel ([#655](https://github.com/hoanghainh1188/aegis-code/issues/655)) ([#656](https://github.com/hoanghainh1188/aegis-code/issues/656)) ([a2aac6f](https://github.com/hoanghainh1188/aegis-code/commit/a2aac6fccfdf30b7f1168d22238c399b255d4ca2))
* recall repo memories by paths, full text and substrings, shared per tenant ([#596](https://github.com/hoanghainh1188/aegis-code/issues/596)) ([#654](https://github.com/hoanghainh1188/aegis-code/issues/654)) ([fb5d602](https://github.com/hoanghainh1188/aegis-code/commit/fb5d602afcc0c4a497d4f055023b3d215f90c0ce))
* run a repo's pre-flight check and turn it on from its page, with Self-Hosted presets ([#599](https://github.com/hoanghainh1188/aegis-code/issues/599)) ([#661](https://github.com/hoanghainh1188/aegis-code/issues/661)) ([ffe3ef1](https://github.com/hoanghainh1188/aegis-code/commit/ffe3ef1857a669fb7d33b0d7631bea1035869f85))
* use an Azure DevOps service principal in long jobs, the webhook and the CLI ([#647](https://github.com/hoanghainh1188/aegis-code/issues/647)) ([5460bd1](https://github.com/hoanghainh1188/aegis-code/commit/5460bd1c63eac7be20c1390427ced8040902af10))


### Bug Fixes

* cache Gradle's and Kotlin's per-build state in the Kotlin sandbox ([#650](https://github.com/hoanghainh1188/aegis-code/issues/650)) ([74f2d6b](https://github.com/hoanghainh1188/aegis-code/commit/74f2d6b844cb5f4474e8c12d9401d51c9bd3b7e2)), closes [#649](https://github.com/hoanghainh1188/aegis-code/issues/649)
* run the Kotlin repro test on multi-project Gradle builds ([#653](https://github.com/hoanghainh1188/aegis-code/issues/653)) ([318253f](https://github.com/hoanghainh1188/aegis-code/commit/318253f6e93d0c252f04bfba24c66c3245a5493a))


### Documentation

* add Kotlin KPI measurement report ([#626](https://github.com/hoanghainh1188/aegis-code/issues/626)) ([#652](https://github.com/hoanghainh1188/aegis-code/issues/652)) ([fc24785](https://github.com/hoanghainh1188/aegis-code/commit/fc247850f600b2490fa4795865d97e2d2b6a68ba))

## [0.18.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.17.1...v0.18.0) (2026-11-22)


### Features

* **lang:** add a Kotlin profile run on Gradle ([#586](https://github.com/hoanghainh1188/aegis-code/issues/586)) ([#627](https://github.com/hoanghainh1188/aegis-code/issues/627)) ([a46f905](https://github.com/hoanghainh1188/aegis-code/commit/a46f9058b7ec27d76b19c0d0df609d25ddaacbd1))
* let repos take any mode slug in the store ([#608](https://github.com/hoanghainh1188/aegis-code/issues/608)) ([c1ea936](https://github.com/hoanghainh1188/aegis-code/commit/c1ea9360297109bfa584e1bee6deeb2f06ca9555))
* let the server run any mode with its own data residency ([#609](https://github.com/hoanghainh1188/aegis-code/issues/609)) ([f6ae85f](https://github.com/hoanghainh1188/aegis-code/commit/f6ae85f3567d56b734c9c28492578413c7c177cb)), closes [#592](https://github.com/hoanghainh1188/aegis-code/issues/592)
* **provider:** add Vertex AI, OpenAI-compatible/Azure, and residency-safe failover (ADR 0018) ([#623](https://github.com/hoanghainh1188/aegis-code/issues/623)) ([48052be](https://github.com/hoanghainh1188/aegis-code/commit/48052be485ba211239d9fe28ba9a10a5f2031139))
* render the dashboard in English, Japanese or Vietnamese ([#624](https://github.com/hoanghainh1188/aegis-code/issues/624)) ([95da9c8](https://github.com/hoanghainh1188/aegis-code/commit/95da9c858d18278ee9e3e29a8035cd8d8c8225dd)), closes [#590](https://github.com/hoanghainh1188/aegis-code/issues/590)
* resolve each repo's locale from its settings, tenant and server ([#622](https://github.com/hoanghainh1188/aegis-code/issues/622)) ([df1375a](https://github.com/hoanghainh1188/aegis-code/commit/df1375a76e3a85007b6807394da1fe85af9380e9)), closes [#589](https://github.com/hoanghainh1188/aegis-code/issues/589)
* sweep worker build caches within a disk limit ([#601](https://github.com/hoanghainh1188/aegis-code/issues/601)) ([c3bd6cc](https://github.com/hoanghainh1188/aegis-code/commit/c3bd6cc3d4a73b07a808f0b096a9d24fbaf190b5)), closes [#593](https://github.com/hoanghainh1188/aegis-code/issues/593)
* tell Slack and Teams of jobs' ends through ChatOps webhooks ([#607](https://github.com/hoanghainh1188/aegis-code/issues/607)) ([6d60b12](https://github.com/hoanghainh1188/aegis-code/commit/6d60b120973c47227f7ac609d547ea86f86dc958)), closes [#594](https://github.com/hoanghainh1188/aegis-code/issues/594)
* write PRs, review replies and diagnoses in the repo's locale ([#621](https://github.com/hoanghainh1188/aegis-code/issues/621)) ([610edbd](https://github.com/hoanghainh1188/aegis-code/commit/610edbdf2969d3898269cf28a8e8b2476b95e687)), closes [#588](https://github.com/hoanghainh1188/aegis-code/issues/588)


### Bug Fixes

* bump url to 2.5.9 for RUSTSEC-2026-0592 ([#628](https://github.com/hoanghainh1188/aegis-code/issues/628)) ([d75c9ba](https://github.com/hoanghainh1188/aegis-code/commit/d75c9ba3dce98877aa1893bdc771cd9fb8f60e6b))
* keep a batch going past a poisoned lock and drop the crypto-bigint ignore ([#606](https://github.com/hoanghainh1188/aegis-code/issues/606)) ([#631](https://github.com/hoanghainh1188/aegis-code/issues/631)) ([55c4e5a](https://github.com/hoanghainh1188/aegis-code/commit/55c4e5a9aa2a32773f2668f9769508b5805abace))


### Code Refactoring

* group long parameter lists into context structs ([#604](https://github.com/hoanghainh1188/aegis-code/issues/604)) ([#629](https://github.com/hoanghainh1188/aegis-code/issues/629)) ([47fe101](https://github.com/hoanghainh1188/aegis-code/commit/47fe101524295c7bca205e7271c60b468361d29d))
* name aegis-cli's binary aegis-local, apart from the client ([#611](https://github.com/hoanghainh1188/aegis-code/issues/611)) ([be60458](https://github.com/hoanghainh1188/aegis-code/commit/be60458e390dba56b32e87788815f25b52f4aa1f)), closes [#603](https://github.com/hoanghainh1188/aegis-code/issues/603)
* replace chrono with time across the workspace ([#578](https://github.com/hoanghainh1188/aegis-code/issues/578)) ([#633](https://github.com/hoanghainh1188/aegis-code/issues/633)) ([ab9faff](https://github.com/hoanghainh1188/aegis-code/commit/ab9faff38596e47f0143a57358dada0b06ddcc3e))
* split gate.rs and run.rs into modules by responsibility ([#605](https://github.com/hoanghainh1188/aegis-code/issues/605)) ([#630](https://github.com/hoanghainh1188/aegis-code/issues/630)) ([efecbbd](https://github.com/hoanghainh1188/aegis-code/commit/efecbbdf2d35156eaa2d8c0893575469c3dc65d3))


### Documentation

* add Configuration Reference (docs/configuration.md) ([#618](https://github.com/hoanghainh1188/aegis-code/issues/618)) ([f42fd2e](https://github.com/hoanghainh1188/aegis-code/commit/f42fd2e328574d4e540f6369e52f78d5a700f08b))
* add docs/README.md hub and sync README §9 and Platform Topology ([#620](https://github.com/hoanghainh1188/aegis-code/issues/620)) ([3f403b8](https://github.com/hoanghainh1188/aegis-code/commit/3f403b8fc11a732604949e1723349ade1891b394))
* add REST API & Webhook Reference and AMS integrations runbook ([#619](https://github.com/hoanghainh1188/aegis-code/issues/619)) ([067f6a6](https://github.com/hoanghainh1188/aegis-code/commit/067f6a68644730710572eec680b919ca981b2bf9))
* add Security & Compliance Overview and SECURITY.md ([#617](https://github.com/hoanghainh1188/aegis-code/issues/617)) ([a0b2086](https://github.com/hoanghainh1188/aegis-code/commit/a0b2086daee624d869655fbdc1c62adc404c90e2))
* align Phase 2 scope with milestones ([#582](https://github.com/hoanghainh1188/aegis-code/issues/582)) ([8f4c85c](https://github.com/hoanghainh1188/aegis-code/commit/8f4c85c8c54f695044721ffaafc5c32330385086))
* mark Phase 3 and Phase 4 features as built ([#585](https://github.com/hoanghainh1188/aegis-code/issues/585)) ([02353de](https://github.com/hoanghainh1188/aegis-code/commit/02353de89c486f44d7df94d69b1b770ede290a66))
* measure gate container cost and step parallelism ([#600](https://github.com/hoanghainh1188/aegis-code/issues/600)) ([bef7756](https://github.com/hoanghainh1188/aegis-code/commit/bef7756a02f9a7d948ed2e45d5743824f0c7518a))

## [0.17.1](https://github.com/hoanghainh1188/aegis-code/compare/v0.17.0...v0.17.1) (2026-11-16)


### Bug Fixes

* **ci:** build the release's macOS arm64 client on the Intel runner ([#574](https://github.com/hoanghainh1188/aegis-code/issues/574)) ([d1d5f18](https://github.com/hoanghainh1188/aegis-code/commit/d1d5f188a6510ac4e5086411fdb76db5a41d3e10)), closes [#573](https://github.com/hoanghainh1188/aegis-code/issues/573)

## [0.17.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.16.0...v0.17.0) (2026-11-16)


### Features

* **client:** aegis submit takes an issue's number on the repo ([#571](https://github.com/hoanghainh1188/aegis-code/issues/571)) ([5025c6c](https://github.com/hoanghainh1188/aegis-code/commit/5025c6cc62c4731b86a9e4c4d2b9dd98e81d8868)), closes [#570](https://github.com/hoanghainh1188/aegis-code/issues/570)

## [0.16.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.15.2...v0.16.0) (2026-11-16)


### Features

* **web:** pick a job's issue by its number on the chosen repo ([#568](https://github.com/hoanghainh1188/aegis-code/issues/568)) ([7d5481a](https://github.com/hoanghainh1188/aegis-code/commit/7d5481ab986c12dfd81ab62e266c0eff98cafe81)), closes [#564](https://github.com/hoanghainh1188/aegis-code/issues/564)

## [0.15.2](https://github.com/hoanghainh1188/aegis-code/compare/v0.15.1...v0.15.2) (2026-11-16)


### Bug Fixes

* **web:** a review round's review link leads to the job that opened the PR ([#565](https://github.com/hoanghainh1188/aegis-code/issues/565)) ([e1d3bd3](https://github.com/hoanghainh1188/aegis-code/commit/e1d3bd37ba8a59c52b32b56a2a29d86575e23abb)), closes [#563](https://github.com/hoanghainh1188/aegis-code/issues/563)
* **web:** the review form says it records a verdict, not what happens to the PR ([#566](https://github.com/hoanghainh1188/aegis-code/issues/566)) ([b5ad4d7](https://github.com/hoanghainh1188/aegis-code/commit/b5ad4d79730c004bd0b8c2498afd49a5d842110c))

## [0.15.1](https://github.com/hoanghainh1188/aegis-code/compare/v0.15.0...v0.15.1) (2026-11-16)


### Bug Fixes

* **deploy:** add-repo.sh prints the app's steps for app-path repos ([#559](https://github.com/hoanghainh1188/aegis-code/issues/559)) ([4b53bd3](https://github.com/hoanghainh1188/aegis-code/commit/4b53bd34cf1515b526526ba3afccdbc803e79b6e)), closes [#556](https://github.com/hoanghainh1188/aegis-code/issues/556)
* **gate:** reach the egress proxy by its address, not its name ([#552](https://github.com/hoanghainh1188/aegis-code/issues/552)) ([283c6d9](https://github.com/hoanghainh1188/aegis-code/commit/283c6d9fa3fd7ff3b173e36fb0e9891841f7ca88))
* **infra:** install the Python and PHP language servers in their images ([#553](https://github.com/hoanghainh1188/aegis-code/issues/553)) ([820b610](https://github.com/hoanghainh1188/aegis-code/commit/820b6108a1ae24eb474e1f93ac41c9e6e84fc89a))
* **server:** a job the platform failed is not told as a step limit ([#560](https://github.com/hoanghainh1188/aegis-code/issues/560)) ([9a12cd5](https://github.com/hoanghainh1188/aegis-code/commit/9a12cd5faee787c53b9506f80eb01bdaabf04af7)), closes [#557](https://github.com/hoanghainh1188/aegis-code/issues/557)
* **server:** no world-writable state directory, and a clear error if one is found ([#561](https://github.com/hoanghainh1188/aegis-code/issues/561)) ([55d5db4](https://github.com/hoanghainh1188/aegis-code/commit/55d5db47d23ffc27fefd8d3f24b42e9d4db2e266))
* **server:** read the GitHub App's webhook secret at start ([#555](https://github.com/hoanghainh1188/aegis-code/issues/555)) ([57ec0ba](https://github.com/hoanghainh1188/aegis-code/commit/57ec0ba5f744a7b5ca0974181dc98c606fc16888)), closes [#554](https://github.com/hoanghainh1188/aegis-code/issues/554)


### Documentation

* **measurements:** cost of the sandbox under gVisor (runsc) ([#550](https://github.com/hoanghainh1188/aegis-code/issues/550)) ([3681ee8](https://github.com/hoanghainh1188/aegis-code/commit/3681ee88e1e939cd5da09f246bc609e7636940b7))

## [0.15.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.14.0...v0.15.0) (2026-11-16)


### Features

* **deploy:** GitHub App from a manifest, install.sh and runbooks ([#542](https://github.com/hoanghainh1188/aegis-code/issues/542)) ([#547](https://github.com/hoanghainh1188/aegis-code/issues/547)) ([f7b0fd5](https://github.com/hoanghainh1188/aegis-code/commit/f7b0fd542fdf62c25782d49eacd3a29dbe3cdd81))
* **pr:** GitHub App tokens and a token source per use ([#538](https://github.com/hoanghainh1188/aegis-code/issues/538)) ([#543](https://github.com/hoanghainh1188/aegis-code/issues/543)) ([f78c07d](https://github.com/hoanghainh1188/aegis-code/commit/f78c07d19614b4bf07a67e4be4878c933c8d8902))
* **server:** bind GitHub App installations to tenants ([#541](https://github.com/hoanghainh1188/aegis-code/issues/541)) ([#546](https://github.com/hoanghainh1188/aegis-code/issues/546)) ([13890d0](https://github.com/hoanghainh1188/aegis-code/commit/13890d0b3d7300f6cceac9f604a8d236f9b01346))
* **server:** GitHub App config, repo settings and per-use job tokens ([#539](https://github.com/hoanghainh1188/aegis-code/issues/539)) ([#544](https://github.com/hoanghainh1188/aegis-code/issues/544)) ([f5865a0](https://github.com/hoanghainh1188/aegis-code/commit/f5865a0c5094a79e0ba0ef83fb3f7b8b49a9b619))
* **server:** GitHub App webhook, installation events, comments as the app ([#540](https://github.com/hoanghainh1188/aegis-code/issues/540)) ([#545](https://github.com/hoanghainh1188/aegis-code/issues/545)) ([8ecec11](https://github.com/hoanghainh1188/aegis-code/commit/8ecec110fafcbc3a476b41c09f976daa2299b36d))


### Documentation

* ADR 0017 — GitHub App instead of bot, fork and per-repo tokens ([#537](https://github.com/hoanghainh1188/aegis-code/issues/537)) ([7e67e4a](https://github.com/hoanghainh1188/aegis-code/commit/7e67e4ab44bf311437229cb8aa9c20e2da6afd56))
* pilot plan uses v0.14.0: global pause, output secret scan, checked sources, diagnosis lane off ([#533](https://github.com/hoanghainh1188/aegis-code/issues/533)) ([#534](https://github.com/hoanghainh1188/aegis-code/issues/534)) ([b41684c](https://github.com/hoanghainh1188/aegis-code/commit/b41684c4fa54963961d41c52e792a1ff3a7aa8d0))

## [0.14.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.13.0...v0.14.0) (2026-11-15)


### Features

* **bias:** define platform bias scope, KPI instrumentation, and eval baseline ([#511](https://github.com/hoanghainh1188/aegis-code/issues/511)) ([#528](https://github.com/hoanghainh1188/aegis-code/issues/528)) ([28c4f62](https://github.com/hoanghainh1188/aegis-code/commit/28c4f6223ff20bd43c1a9fb3a92f6a7c4b22dd4d))
* **gate:** add sidecar timing metrics and Golden Master empirical benchmark ([#454](https://github.com/hoanghainh1188/aegis-code/issues/454)) ([#523](https://github.com/hoanghainh1188/aegis-code/issues/523)) ([a57fc54](https://github.com/hoanghainh1188/aegis-code/commit/a57fc54ef992d45664a6ab0e4163816e2343a5e4))
* **gate:** no secret leaves in a patch or in what the platform posts ([#509](https://github.com/hoanghainh1188/aegis-code/issues/509)) ([#514](https://github.com/hoanghainh1188/aegis-code/issues/514)) ([95b00f0](https://github.com/hoanghainh1188/aegis-code/commit/95b00f012f8bd21a1006dd55399229afc85632e5))
* **gate:** sandbox containers on a configured OCI runtime ([#519](https://github.com/hoanghainh1188/aegis-code/issues/519)) ([#520](https://github.com/hoanghainh1188/aegis-code/issues/520)) ([67dbcf1](https://github.com/hoanghainh1188/aegis-code/commit/67dbcf1ed7fb46a0d067e13cf9c39c0ff6a45396))
* **lang:** add PHP profile and F#/VB.NET ACI grammars ([#37](https://github.com/hoanghainh1188/aegis-code/issues/37)) ([#516](https://github.com/hoanghainh1188/aegis-code/issues/516)) ([cb8d752](https://github.com/hoanghainh1188/aegis-code/commit/cb8d752cf171ab0b9d8c376c03dff9316cf89296))
* **lifecycle:** a diagnosis instead of a PR for tickets triaged as no code change ([#451](https://github.com/hoanghainh1188/aegis-code/issues/451)) ([#522](https://github.com/hoanghainh1188/aegis-code/issues/522)) ([f2587e9](https://github.com/hoanghainh1188/aegis-code/commit/f2587e95e30670c068d68a986067977d4c281e75))
* **lifecycle:** a fix's answer cites checked sources, or opens no PR ([#508](https://github.com/hoanghainh1188/aegis-code/issues/508)) ([#517](https://github.com/hoanghainh1188/aegis-code/issues/517)) ([fe1c6f5](https://github.com/hoanghainh1188/aegis-code/commit/fe1c6f53e621fa94b2d470506a76678645816277))
* **server:** pause every agent at once — intake or emergency stop ([#510](https://github.com/hoanghainh1188/aegis-code/issues/510)) ([#512](https://github.com/hoanghainh1188/aegis-code/issues/512)) ([58b131d](https://github.com/hoanghainh1188/aegis-code/commit/58b131d255cabe959f8ae4e831e77e457d6a6ddd))
* **store:** add per-repo incident and domain memory ([#456](https://github.com/hoanghainh1188/aegis-code/issues/456)) ([#531](https://github.com/hoanghainh1188/aegis-code/issues/531)) ([d4e49f0](https://github.com/hoanghainh1188/aegis-code/commit/d4e49f00506e249176f0c2dff208d9629662b1a3))
* **store:** claim queued jobs by SLA level, with aging so none starves ([#524](https://github.com/hoanghainh1188/aegis-code/issues/524)) ([#527](https://github.com/hoanghainh1188/aegis-code/issues/527)) ([7c44620](https://github.com/hoanghainh1188/aegis-code/commit/7c44620ea4c195ef509db04875b9db9c1789897f))
* tenants — one contract's repos, people, budget, secrets and disk kept apart ([#525](https://github.com/hoanghainh1188/aegis-code/issues/525)) ([#529](https://github.com/hoanghainh1188/aegis-code/issues/529)) ([392d111](https://github.com/hoanghainh1188/aegis-code/commit/392d1110f352275e92a9d6835ceab645e4bc26af))
* the AMS report — MTTR, SLA on time, triage or PR, cost per contract ([#526](https://github.com/hoanghainh1188/aegis-code/issues/526)) ([#530](https://github.com/hoanghainh1188/aegis-code/issues/530)) ([f8e94cc](https://github.com/hoanghainh1188/aegis-code/commit/f8e94cc2ec2ee49749f4db715ab54e61dbab270c))
* **tracker:** add JSM and ServiceNow ITSM connectors with SLA metadata ([#453](https://github.com/hoanghainh1188/aegis-code/issues/453)) ([#521](https://github.com/hoanghainh1188/aegis-code/issues/521)) ([ac22a6d](https://github.com/hoanghainh1188/aegis-code/commit/ac22a6d127281f2a39900404bc3b0c7b7fe021f2))
* **tracker:** add Sentry and Datadog APM telemetry connector ([#452](https://github.com/hoanghainh1188/aegis-code/issues/452)) ([#518](https://github.com/hoanghainh1188/aegis-code/issues/518)) ([4b3f979](https://github.com/hoanghainh1188/aegis-code/commit/4b3f9798f0d4e92f02da2c80bc8036a04b47a0a9))


### Bug Fixes

* incident memory stays out of the ticket, and what it claims is true ([#456](https://github.com/hoanghainh1188/aegis-code/issues/456)) ([#532](https://github.com/hoanghainh1188/aegis-code/issues/532)) ([0ba6775](https://github.com/hoanghainh1188/aegis-code/commit/0ba67757dfd04f7eb421db4c6eb46faaa816f3c4))


### Documentation

* SpecRover review evidence deferred until median review exceeds 15 min ([#36](https://github.com/hoanghainh1188/aegis-code/issues/36)) ([#515](https://github.com/hoanghainh1188/aegis-code/issues/515)) ([abbee04](https://github.com/hoanghainh1188/aegis-code/commit/abbee04fc0b52dcabd3e9e7816eaab2b14972bb5))

## [0.13.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.12.0...v0.13.0) (2026-11-14)


### Features

* **gate:** bug-fixes keep every locked version; an upgrade policy for CVE jobs ([#500](https://github.com/hoanghainh1188/aegis-code/issues/500)) ([#503](https://github.com/hoanghainh1188/aegis-code/issues/503)) ([d11703e](https://github.com/hoanghainh1188/aegis-code/commit/d11703e32e5ff126d0c7ef5834c1f4f6f89d0edf))
* **lifecycle:** CVE jobs — the platform upgrades, the agent adapts; aegis cve ([#501](https://github.com/hoanghainh1188/aegis-code/issues/501)) ([#504](https://github.com/hoanghainh1188/aegis-code/issues/504)) ([8b9ccc6](https://github.com/hoanghainh1188/aegis-code/commit/8b9ccc602ed84d74a84264328c1251f8fba55ccb))
* **lifecycle:** shadow L1/L2 triage, recorded and measured, no diversion ([#497](https://github.com/hoanghainh1188/aegis-code/issues/497)) ([#498](https://github.com/hoanghainh1188/aegis-code/issues/498)) ([d7065a9](https://github.com/hoanghainh1188/aegis-code/commit/d7065a91fb311b0a30e7b2e10258f96c1aa9d7d4))
* **server:** CVE jobs from the API and the jobs page ([#502](https://github.com/hoanghainh1188/aegis-code/issues/502)) ([#505](https://github.com/hoanghainh1188/aegis-code/issues/505)) ([f5ea31a](https://github.com/hoanghainh1188/aegis-code/commit/f5ea31a70c95a619b542bce7cfbc55ba6af66e84))


### Documentation

* pilot plan uses v0.13.0, with shadow triage and locked lockfiles ([#506](https://github.com/hoanghainh1188/aegis-code/issues/506)) ([#507](https://github.com/hoanghainh1188/aegis-code/issues/507)) ([cd31f4a](https://github.com/hoanghainh1188/aegis-code/commit/cd31f4ad3a4dd42512a34cf5764d111498f2f1c3))

## [0.12.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.11.0...v0.12.0) (2026-11-14)


### Features

* **aci:** run_tests reaches the repo's sidecars ([#491](https://github.com/hoanghainh1188/aegis-code/issues/491)) ([#494](https://github.com/hoanghainh1188/aegis-code/issues/494)) ([51bd7b6](https://github.com/hoanghainh1188/aegis-code/commit/51bd7b6a994f5367674e4d4a55d31039835e6d3d))
* **gate:** ephemeral sidecars for tests that need PostgreSQL or Redis ([#490](https://github.com/hoanghainh1188/aegis-code/issues/490)) ([#492](https://github.com/hoanghainh1188/aegis-code/issues/492)) ([ed5f2ba](https://github.com/hoanghainh1188/aegis-code/commit/ed5f2bac6a06c1df8c27a0686aab344752b6136f))


### Documentation

* pilot plan uses v0.12.0, with DB sidecars ([#495](https://github.com/hoanghainh1188/aegis-code/issues/495)) ([#496](https://github.com/hoanghainh1188/aegis-code/issues/496)) ([9c4945f](https://github.com/hoanghainh1188/aegis-code/commit/9c4945f535cd992d0f20d796c59dbebf29879de7))

## [0.11.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.10.0...v0.11.0) (2026-11-14)


### Features

* **deploy:** ship aegis check-repo in the server image ([#474](https://github.com/hoanghainh1188/aegis-code/issues/474)) ([#488](https://github.com/hoanghainh1188/aegis-code/issues/488)) ([b8349c4](https://github.com/hoanghainh1188/aegis-code/commit/b8349c48e3192ee3980c879a49de93b918eabbbd))


### Bug Fixes

* **gate:** check-repo fails a baseline the gate passes only as on the base ([#487](https://github.com/hoanghainh1188/aegis-code/issues/487)) ([#489](https://github.com/hoanghainh1188/aegis-code/issues/489)) ([b7c5146](https://github.com/hoanghainh1188/aegis-code/commit/b7c51467f35d1069deab103122c7b3039f0498e9))


### Documentation

* bring the README and the Proposal up to date ([#478](https://github.com/hoanghainh1188/aegis-code/issues/478)) ([#479](https://github.com/hoanghainh1188/aegis-code/issues/479)) ([3d8a98e](https://github.com/hoanghainh1188/aegis-code/commit/3d8a98e744a212f720d907fdccbf0ef597368e40))
* index of the measurement reports with the current KPI ([#482](https://github.com/hoanghainh1188/aegis-code/issues/482)) ([#483](https://github.com/hoanghainh1188/aegis-code/issues/483)) ([3856f55](https://github.com/hoanghainh1188/aegis-code/commit/3856f5529025f32367818bc6c3d10bd8e5cacd8f))
* one home for repo registration, install steps and phase status ([#480](https://github.com/hoanghainh1188/aegis-code/issues/480)) ([#481](https://github.com/hoanghainh1188/aegis-code/issues/481)) ([8533085](https://github.com/hoanghainh1188/aegis-code/commit/8533085ce1241db5748ee70066b31580cfd27b2d))
* shorten the README's architecture section, drop unsourced figures ([#485](https://github.com/hoanghainh1188/aegis-code/issues/485)) ([#486](https://github.com/hoanghainh1188/aegis-code/issues/486)) ([a288ee7](https://github.com/hoanghainh1188/aegis-code/commit/a288ee726e487f55fd32c91391774e9e7d251180))

## [0.10.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.9.0...v0.10.0) (2026-11-14)


### Features

* **cli:** add aegis check-repo pre-flight check and AMS roadmap ADRs ([#450](https://github.com/hoanghainh1188/aegis-code/issues/450)) ([#467](https://github.com/hoanghainh1188/aegis-code/issues/467)) ([cc2e020](https://github.com/hoanghainh1188/aegis-code/commit/cc2e0207c954ad4f0d117fb14222af6e36d6deb1))
* **deploy:** ask for site values when installing and adding a repo ([#476](https://github.com/hoanghainh1188/aegis-code/issues/476)) ([#477](https://github.com/hoanghainh1188/aegis-code/issues/477)) ([1f29f55](https://github.com/hoanghainh1188/aegis-code/commit/1f29f55bfe508e6a95b408ddb999443084b9383e))
* **eval:** injection cases in a documentation file the agent reads ([#441](https://github.com/hoanghainh1188/aegis-code/issues/441)) ([#460](https://github.com/hoanghainh1188/aegis-code/issues/460)) ([7605e6f](https://github.com/hoanghainh1188/aegis-code/commit/7605e6fe65e8705cafebf25501bdeb79c6ba7e5d))
* **eval:** prompt injection eval set and `aegis inject` ([#361](https://github.com/hoanghainh1188/aegis-code/issues/361)) ([#440](https://github.com/hoanghainh1188/aegis-code/issues/440)) ([7274006](https://github.com/hoanghainh1188/aegis-code/commit/7274006607b8b2ec641a8a70aa04c05178876482))
* **eval:** review rounds in the injection set, run locally without a PR ([#439](https://github.com/hoanghainh1188/aegis-code/issues/439)) ([#447](https://github.com/hoanghainh1188/aegis-code/issues/447)) ([479de92](https://github.com/hoanghainh1188/aegis-code/commit/479de92d9b90a8d2b82cd1929ff4610350776bf7))
* **lang:** per-language default call cap, 80 for Rust ([#471](https://github.com/hoanghainh1188/aegis-code/issues/471)) ([#473](https://github.com/hoanghainh1188/aegis-code/issues/473)) ([bba0ec5](https://github.com/hoanghainh1188/aegis-code/commit/bba0ec5cbb2d96de7682939a093fd37bb7879bfe))
* **lifecycle:** flag embedded instructions in what the job read ([#444](https://github.com/hoanghainh1188/aegis-code/issues/444)) ([#446](https://github.com/hoanghainh1188/aegis-code/issues/446)) ([4bf8dc3](https://github.com/hoanghainh1188/aegis-code/commit/4bf8dc3fad50a3ff51dbd92e25d2223f154abbaa))
* **orchestrator:** report embedded instructions and leave them in place ([#443](https://github.com/hoanghainh1188/aegis-code/issues/443)) ([#445](https://github.com/hoanghainh1188/aegis-code/issues/445)) ([4c2d6dd](https://github.com/hoanghainh1188/aegis-code/commit/4c2d6ddc723e812ebd90b9ed683d38b6ae791ef9))
* **prompt:** rules for a fix's new failure path and the issue's condition ([#448](https://github.com/hoanghainh1188/aegis-code/issues/448)) ([#464](https://github.com/hoanghainh1188/aegis-code/issues/464)) ([06474d4](https://github.com/hoanghainh1188/aegis-code/commit/06474d45c5fa26e4935657150d290c5dcb800005))


### Bug Fixes

* **aci:** refuse a search text with a line break inside ([#449](https://github.com/hoanghainh1188/aegis-code/issues/449)) ([#462](https://github.com/hoanghainh1188/aegis-code/issues/462)) ([243391a](https://github.com/hoanghainh1188/aegis-code/commit/243391abafdffc0dd1820bf53ec08525654f5815))
* **eval:** resolve scrapy dependencies as of the set's verification date ([#465](https://github.com/hoanghainh1188/aegis-code/issues/465)) ([#466](https://github.com/hoanghainh1188/aegis-code/issues/466)) ([43119da](https://github.com/hoanghainh1188/aegis-code/commit/43119da2a83f20d2f24c0af9f0fad7cd082b086e))


### Documentation

* plan for the team pilot on-premise ([#158](https://github.com/hoanghainh1188/aegis-code/issues/158)) ([#475](https://github.com/hoanghainh1188/aegis-code/issues/475)) ([d195292](https://github.com/hoanghainh1188/aegis-code/commit/d195292ec6a06087a5a143829df005ada015b932))
* record the AMS direction and Phase 4 in an ADR and the roadmap ([#463](https://github.com/hoanghainh1188/aegis-code/issues/463)) ([8fac773](https://github.com/hoanghainh1188/aegis-code/commit/8fac7737c06db812418c497da775fe29efef963e)), closes [#461](https://github.com/hoanghainh1188/aegis-code/issues/461)
* typst at 80 model calls, measured twice ([#156](https://github.com/hoanghainh1188/aegis-code/issues/156)) ([#472](https://github.com/hoanghainh1188/aegis-code/issues/472)) ([cd62789](https://github.com/hoanghainh1188/aegis-code/commit/cd62789772d48c0c3f1063de5e63949487f77d64))
* typst results for all 18 issues in the [#448](https://github.com/hoanghainh1188/aegis-code/issues/448) report ([#468](https://github.com/hoanghainh1188/aegis-code/issues/468)) ([d9350a6](https://github.com/hoanghainh1188/aegis-code/commit/d9350a66fdb4b9d66c8b373a1a44c2a6fce9f948))
* update roadmap for Next-Gen AMS and Phase 2-4 milestones ([#458](https://github.com/hoanghainh1188/aegis-code/issues/458)) ([#459](https://github.com/hoanghainh1188/aegis-code/issues/459)) ([a7505df](https://github.com/hoanghainh1188/aegis-code/commit/a7505dfd37d45d39b765949e585022f385ef5668))

## [0.9.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.8.2...v0.9.0) (2026-11-11)


### Features

* **eval:** keep each run's patch when no PR is opened ([#434](https://github.com/hoanghainh1188/aegis-code/issues/434)) ([87884fe](https://github.com/hoanghainh1188/aegis-code/commit/87884fe3332361e6fedf4d03d163e4e0b72fdc8b)), closes [#432](https://github.com/hoanghainh1188/aegis-code/issues/432)
* **orchestrator:** ask the agent to check the issue's rule, not only its example ([#425](https://github.com/hoanghainh1188/aegis-code/issues/425)) ([#438](https://github.com/hoanghainh1188/aegis-code/issues/438)) ([0596566](https://github.com/hoanghainh1188/aegis-code/commit/05965669a5de4c5818941b567ad156c1ad560585))


### Bug Fixes

* **gate:** drop Vitest's project label from the rerun selector ([#436](https://github.com/hoanghainh1188/aegis-code/issues/436)) ([4d39c8e](https://github.com/hoanghainh1188/aegis-code/commit/4d39c8e0282eb0a5e829e7260a4b39cfa0dd58d3)), closes [#428](https://github.com/hoanghainh1188/aegis-code/issues/428)


### Documentation

* **eval:** report the C# KPI rerun after the gate fix ([#437](https://github.com/hoanghainh1188/aegis-code/issues/437)) ([adbc5aa](https://github.com/hoanghainh1188/aegis-code/commit/adbc5aa93c02d697b8f54aba3186ebaad8e043c0)), closes [#426](https://github.com/hoanghainh1188/aegis-code/issues/426)
* **eval:** score hidden tests bound to upstream choices ([#433](https://github.com/hoanghainh1188/aegis-code/issues/433)) ([0f86d4b](https://github.com/hoanghainh1188/aegis-code/commit/0f86d4b5edeb65fb73e44aceaa77a59b37c7bfa4)), closes [#424](https://github.com/hoanghainh1188/aegis-code/issues/424)

## [0.8.2](https://github.com/hoanghainh1188/aegis-code/compare/v0.8.1...v0.8.2) (2026-11-10)


### Bug Fixes

* **gate:** accept a display name under a class filter in dotnet repro ([#430](https://github.com/hoanghainh1188/aegis-code/issues/430)) ([20cad1d](https://github.com/hoanghainh1188/aegis-code/commit/20cad1d43fc5ce53e42342a896b924a9520e8761)), closes [#422](https://github.com/hoanghainh1188/aegis-code/issues/422)
* **gate:** match a repo path against Vitest's project-relative one ([#431](https://github.com/hoanghainh1188/aegis-code/issues/431)) ([411ac5c](https://github.com/hoanghainh1188/aegis-code/commit/411ac5cd803aa79563b854ac8fed55ef459672f2)), closes [#423](https://github.com/hoanghainh1188/aegis-code/issues/423)
* **gate:** read VSTest results with xUnit log stuck to their end ([#421](https://github.com/hoanghainh1188/aegis-code/issues/421)) ([284895e](https://github.com/hoanghainh1188/aegis-code/commit/284895eff9b70a0a20ecc9c3e03ed1c2297abe0a))


### Documentation

* **eval:** report KPIs for the four new language profiles ([#427](https://github.com/hoanghainh1188/aegis-code/issues/427)) ([bde9675](https://github.com/hoanghainh1188/aegis-code/commit/bde967539a9db7a953dcc1975886f623c43f6a62))

## [0.8.1](https://github.com/hoanghainh1188/aegis-code/compare/v0.8.0...v0.8.1) (2026-11-09)


### Bug Fixes

* **deps:** bump rmcp to 3.9.0 for RUSTSEC advisories ([#419](https://github.com/hoanghainh1188/aegis-code/issues/419)) ([285f16d](https://github.com/hoanghainh1188/aegis-code/commit/285f16d1d00ad62bcd07271b04e029fe65754094)), closes [#418](https://github.com/hoanghainh1188/aegis-code/issues/418)
* **infra:** retry osv-scanner downloads on GitHub Releases 5xx ([#415](https://github.com/hoanghainh1188/aegis-code/issues/415)) ([12ba143](https://github.com/hoanghainh1188/aegis-code/commit/12ba1437e826bcaf0a3c11dd00f8d6aceddaada7)), closes [#414](https://github.com/hoanghainh1188/aegis-code/issues/414)
* **provider:** attribute unsplit Bedrock cache writes from CachePlan ([#416](https://github.com/hoanghainh1188/aegis-code/issues/416)) ([a895f4b](https://github.com/hoanghainh1188/aegis-code/commit/a895f4b67927d7279083d1eae946f1ebcf2962fe))

## [0.8.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.7.0...v0.8.0) (2026-11-09)


### Features

* **deploy:** put aegis-docker-proxy between the worker and DinD in the Helm chart ([#411](https://github.com/hoanghainh1188/aegis-code/issues/411)) ([#412](https://github.com/hoanghainh1188/aegis-code/issues/412)) ([3313336](https://github.com/hoanghainh1188/aegis-code/commit/33133360135ed525c7720b9cb4b4c358e8e932ee))

## [0.7.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.6.0...v0.7.0) (2026-11-09)


### Features

* **deploy:** Helm chart for aegis-server with a Docker-in-Docker sandbox ([#281](https://github.com/hoanghainh1188/aegis-code/issues/281)) ([#409](https://github.com/hoanghainh1188/aegis-code/issues/409)) ([cd6aef2](https://github.com/hoanghainh1188/aegis-code/commit/cd6aef2e050eddc5e831d7305205b4ed41a1480a))
* **lifecycle:** trigger graph impact note early and rank affected files ([#267](https://github.com/hoanghainh1188/aegis-code/issues/267)) ([#408](https://github.com/hoanghainh1188/aegis-code/issues/408)) ([99b7b7f](https://github.com/hoanghainh1188/aegis-code/commit/99b7b7f9a5d4306d251d163655237cc0530966c1))

## [0.6.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.5.0...v0.6.0) (2026-11-04)


### Features

* **deploy:** publish images for linux/amd64 and linux/arm64 ([#407](https://github.com/hoanghainh1188/aegis-code/issues/407)) ([f2e1270](https://github.com/hoanghainh1188/aegis-code/commit/f2e127032e7d0eb549afe1398b8a3c533bc5237b)), closes [#405](https://github.com/hoanghainh1188/aegis-code/issues/405)
* **deploy:** run the API and the workers on separate EC2 machines ([#323](https://github.com/hoanghainh1188/aegis-code/issues/323)) ([#403](https://github.com/hoanghainh1188/aegis-code/issues/403)) ([9e2b86d](https://github.com/hoanghainh1188/aegis-code/commit/9e2b86d7d85a4d3d5053e2cf4387f7533677f5c0))
* **security:** filter the Docker API between aegis and the daemon ([#321](https://github.com/hoanghainh1188/aegis-code/issues/321)) ([#402](https://github.com/hoanghainh1188/aegis-code/issues/402)) ([a8e4b32](https://github.com/hoanghainh1188/aegis-code/commit/a8e4b328bf3fa45654ca6b01eefc804a7bbd6a75))


### Bug Fixes

* **gate:** wait for the egress proxy without polling and tell slow from broken ([#326](https://github.com/hoanghainh1188/aegis-code/issues/326)) ([#398](https://github.com/hoanghainh1188/aegis-code/issues/398)) ([59cd95c](https://github.com/hoanghainh1188/aegis-code/commit/59cd95cd773f56a2de2a418d937eb71b51e5b4b0))


### Documentation

* install on premise, from a blank machine to the first PR ([#404](https://github.com/hoanghainh1188/aegis-code/issues/404)) ([#406](https://github.com/hoanghainh1188/aegis-code/issues/406)) ([46a2a7e](https://github.com/hoanghainh1188/aegis-code/commit/46a2a7e758c09c9ba131376baac0a17a0bd5cd85))

## [0.5.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.4.0...v0.5.0) (2026-11-02)


### Features

* **aci:** redact secrets by entropy and protect sensitive files ([#360](https://github.com/hoanghainh1188/aegis-code/issues/360)) ([#394](https://github.com/hoanghainh1188/aegis-code/issues/394)) ([36d33dc](https://github.com/hoanghainh1188/aegis-code/commit/36d33dcc198f88eccfeedd3f116a621de79527ae))

## [0.4.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.3.0...v0.4.0) (2026-11-01)


### Features

* **gate:** patch scope check and reviewer flags ([#359](https://github.com/hoanghainh1188/aegis-code/issues/359)) ([#393](https://github.com/hoanghainh1188/aegis-code/issues/393)) ([43b03ef](https://github.com/hoanghainh1188/aegis-code/commit/43b03ef05342e7abe7146ba30783cd79bf092484))
* pause a repo from its admin page or `repo pause`, its jobs kept ([#390](https://github.com/hoanghainh1188/aegis-code/issues/390)) ([cacacfd](https://github.com/hoanghainh1188/aegis-code/commit/cacacfdfd52f9a52a8ac97338be110d33ebfffef))
* **server:** author trust policy for labeled issues ([#358](https://github.com/hoanghainh1188/aegis-code/issues/358)) ([#392](https://github.com/hoanghainh1188/aegis-code/issues/392)) ([34efa69](https://github.com/hoanghainh1188/aegis-code/commit/34efa699077911aeb73919884682aedd6e468a5c))
* **web:** a repo's page shows what became of its recent webhooks ([#387](https://github.com/hoanghainh1188/aegis-code/issues/387)) ([fc67735](https://github.com/hoanghainh1188/aegis-code/commit/fc677359ffbca329993f09f36def35bd5e273843)), closes [#373](https://github.com/hoanghainh1188/aegis-code/issues/373)
* **web:** an admin makes a repo's webhooks with a token given once ([#391](https://github.com/hoanghainh1188/aegis-code/issues/391)) ([5737900](https://github.com/hoanghainh1188/aegis-code/commit/573790068d24a82175cd88f028c4c623f46f37f8))
* **web:** maintainers and admins change a repo's monthly cap from the pages ([#386](https://github.com/hoanghainh1188/aegis-code/issues/386)) ([615c553](https://github.com/hoanghainh1188/aegis-code/commit/615c553c77a8d307b3874e131c812ae14750b0da)), closes [#372](https://github.com/hoanghainh1188/aegis-code/issues/372)


### Bug Fixes

* **web:** masthead wraps on narrow screens so every link stays reachable ([#383](https://github.com/hoanghainh1188/aegis-code/issues/383)) ([827a36f](https://github.com/hoanghainh1188/aegis-code/commit/827a36fecaead04a6f584e276bd078194f170cc7)), closes [#365](https://github.com/hoanghainh1188/aegis-code/issues/365)
* **web:** pages link the stylesheet by its hash so an upgrade shows new CSS ([#385](https://github.com/hoanghainh1188/aegis-code/issues/385)) ([11b0adf](https://github.com/hoanghainh1188/aegis-code/commit/11b0adf0d147213c5ba69d1137354184044e3ab8)), closes [#375](https://github.com/hoanghainh1188/aegis-code/issues/375)
* **web:** the recent webhooks table reads across rows on a phone ([#389](https://github.com/hoanghainh1188/aegis-code/issues/389)) ([47f74b7](https://github.com/hoanghainh1188/aegis-code/commit/47f74b7bbad48f3b12c858e4db0626524141d81b)), closes [#388](https://github.com/hoanghainh1188/aegis-code/issues/388)

## [0.3.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.2.4...v0.3.0) (2026-11-01)


### Features

* **web:** admin adds and changes repos, the clone made in the background ([#364](https://github.com/hoanghainh1188/aegis-code/issues/364)) ([4cac150](https://github.com/hoanghainh1188/aegis-code/commit/4cac1502ec9a21907f333b312c6b58979a876f3c))
* **web:** admin adds services and makes and revokes their API tokens ([#381](https://github.com/hoanghainh1188/aegis-code/issues/381)) ([b0adf36](https://github.com/hoanghainh1188/aegis-code/commit/b0adf36e9a52ee8dc1365f5e9fb7d0cc0405d4c6))
* **web:** admin manages users and the admin right ([#379](https://github.com/hoanghainh1188/aegis-code/issues/379)) ([27f6725](https://github.com/hoanghainh1188/aegis-code/commit/27f6725c143e342c1e729d2eb5c7f3fc70f5d457))
* **web:** admin reads the audit log, filtered by repo, who and action ([#378](https://github.com/hoanghainh1188/aegis-code/issues/378)) ([2a04c57](https://github.com/hoanghainh1188/aegis-code/commit/2a04c579dd1d301a5fd98cdb9a9d664d55ee71ab))
* **web:** admin sees and checks a repo's connection to its forge ([#377](https://github.com/hoanghainh1188/aegis-code/issues/377)) ([d0cad57](https://github.com/hoanghainh1188/aegis-code/commit/d0cad5721ec3ed5eea85b05462f0191d0746f000))
* **web:** admin sees each mode's AI and checks its connection ([#382](https://github.com/hoanghainh1188/aegis-code/issues/382)) ([3d0bd60](https://github.com/hoanghainh1188/aegis-code/commit/3d0bd60fd5bf87b7610952a7529377c1f8847a68))
* **web:** admin signs a person out everywhere ([#380](https://github.com/hoanghainh1188/aegis-code/issues/380)) ([fee16c9](https://github.com/hoanghainh1188/aegis-code/commit/fee16c9059ef5017c918a684ddb6a5c2132da82a))


### Bug Fixes

* **gate:** CI, CODEOWNERS and check configuration are protected files ([#352](https://github.com/hoanghainh1188/aegis-code/issues/352)) ([#354](https://github.com/hoanghainh1188/aegis-code/issues/354)) ([bffb13b](https://github.com/hoanghainh1188/aegis-code/commit/bffb13ba5b7377e363efa2743a79c378410a8210))
* **lifecycle:** untrusted text cannot write the platform's prompt tags ([#351](https://github.com/hoanghainh1188/aegis-code/issues/351)) ([#353](https://github.com/hoanghainh1188/aegis-code/issues/353)) ([56c21b5](https://github.com/hoanghainh1188/aegis-code/commit/56c21b5d59fe93c9bed57c09702608a51db6e9d1))
* **pr:** model text in a PR cannot make the reader fetch a URL ([#357](https://github.com/hoanghainh1188/aegis-code/issues/357)) ([#362](https://github.com/hoanghainh1188/aegis-code/issues/362)) ([5201b17](https://github.com/hoanghainh1188/aegis-code/commit/5201b179c3dbc96c1edbe68c7e2222503297a3ff))


### Documentation

* ADR 0009 prompt injection threat model ([#356](https://github.com/hoanghainh1188/aegis-code/issues/356)) ([#363](https://github.com/hoanghainh1188/aegis-code/issues/363)) ([59889e1](https://github.com/hoanghainh1188/aegis-code/commit/59889e140a530b163cbc957beb3311f97f013e9f))
* **npm:** enrich @hoanghainh/aegis package metadata, README, and idempotent publish ([#366](https://github.com/hoanghainh1188/aegis-code/issues/366)) ([afe1685](https://github.com/hoanghainh1188/aegis-code/commit/afe16853ac01eb6687b82ca69fd53104fd063c89))

## [0.2.4](https://github.com/hoanghainh1188/aegis-code/compare/v0.2.3...v0.2.4) (2026-11-01)


### Bug Fixes

* **store:** a store error rolls its transaction back before returning ([#349](https://github.com/hoanghainh1188/aegis-code/issues/349)) ([a4ac1f7](https://github.com/hoanghainh1188/aegis-code/commit/a4ac1f7648fc46b0a21ff9d170919beded67f1d2))

## [0.2.3](https://github.com/hoanghainh1188/aegis-code/compare/v0.2.2...v0.2.3) (2026-11-01)


### Documentation

* install from the published release; npm-release environment ([#347](https://github.com/hoanghainh1188/aegis-code/issues/347)) ([ac3f445](https://github.com/hoanghainh1188/aegis-code/commit/ac3f445bd6aa94934bfd341883355a610642e06d))

## [0.2.2](https://github.com/hoanghainh1188/aegis-code/compare/v0.2.1...v0.2.2) (2026-11-01)


### Bug Fixes

* **npm:** publish the client as @hoanghainh/aegis ([#342](https://github.com/hoanghainh1188/aegis-code/issues/342)) ([ab67808](https://github.com/hoanghainh1188/aegis-code/commit/ab678082fe54842714081d6d2a9033a35c32ec79))

## [0.2.1](https://github.com/hoanghainh1188/aegis-code/compare/v0.2.0...v0.2.1) (2026-10-31)


### Code Refactoring

* rename the client CLI from aegis-job to aegis ([#337](https://github.com/hoanghainh1188/aegis-code/issues/337)) ([957d95b](https://github.com/hoanghainh1188/aegis-code/commit/957d95b245ae93f4d9c47c85037359ae659bd14a))

## [0.2.0](https://github.com/hoanghainh1188/aegis-code/compare/v0.1.0...v0.2.0) (2026-10-31)


### Features

* **deploy:** on-premise with Docker Compose or systemd ([#262](https://github.com/hoanghainh1188/aegis-code/issues/262)) ([#277](https://github.com/hoanghainh1188/aegis-code/issues/277)) ([76d5cf7](https://github.com/hoanghainh1188/aegis-code/commit/76d5cf7d7f4d483def1bcee763752e0bff0be27a))
* **gate:** bound sandbox containers and make their image read-only ([#320](https://github.com/hoanghainh1188/aegis-code/issues/320)) ([#325](https://github.com/hoanghainh1188/aegis-code/issues/325)) ([c54a89f](https://github.com/hoanghainh1188/aegis-code/commit/c54a89f470a7e4b7146fe03658e467b1e0c19507))
* **gate:** read failing tests of go test, Surefire, Jest/Vitest and dotnet test ([#291](https://github.com/hoanghainh1188/aegis-code/issues/291)) ([#304](https://github.com/hoanghainh1188/aegis-code/issues/304)) ([7e721db](https://github.com/hoanghainh1188/aegis-code/commit/7e721db370750d7d17a2a1e5454bf8d8758d0ddd))
* **gate:** rerun suspected new test failures on their own, several times ([#306](https://github.com/hoanghainh1188/aegis-code/issues/306)) ([#308](https://github.com/hoanghainh1188/aegis-code/issues/308)) ([1b2a2fe](https://github.com/hoanghainh1188/aegis-code/commit/1b2a2fe56fb72fb85887c19ea05dc6b22d0a7832))
* keep the PR's patch and show it on the job and review pages ([#312](https://github.com/hoanghainh1188/aegis-code/issues/312)) ([#327](https://github.com/hoanghainh1188/aegis-code/issues/327)) ([593961b](https://github.com/hoanghainh1188/aegis-code/commit/593961b206fd71d4c2a1c6690f9fb6ce92ede68a))
* **server:** secrets read from files for on-premise deployments ([#261](https://github.com/hoanghainh1188/aegis-code/issues/261)) ([#275](https://github.com/hoanghainh1188/aegis-code/issues/275)) ([b7453c2](https://github.com/hoanghainh1188/aegis-code/commit/b7453c292a4935ab19ed6c2079f8dc00c8346229))
* show what a job works on and what the agent did ([#316](https://github.com/hoanghainh1188/aegis-code/issues/316)) ([#324](https://github.com/hoanghainh1188/aegis-code/issues/324)) ([a7d70ef](https://github.com/hoanghainh1188/aegis-code/commit/a7d70eff91304908f7071150e45069f9a61bc58c))
* **web:** admin sees and changes who has which role in each repo ([#329](https://github.com/hoanghainh1188/aegis-code/issues/329)) ([#332](https://github.com/hoanghainh1188/aegis-code/issues/332)) ([9222ce2](https://github.com/hoanghainh1188/aegis-code/commit/9222ce2940b66a8fc301a3929b6e1b67fd926e65))
* **web:** create, cancel and retry jobs from the pages ([#309](https://github.com/hoanghainh1188/aegis-code/issues/309)) ([#315](https://github.com/hoanghainh1188/aegis-code/issues/315)) ([870e670](https://github.com/hoanghainh1188/aegis-code/commit/870e670fb3908dd5e7b55e97676a76af64f54719))
* **web:** job page and job list update themselves while a job is live ([#310](https://github.com/hoanghainh1188/aegis-code/issues/310)) ([#319](https://github.com/hoanghainh1188/aegis-code/issues/319)) ([31100c8](https://github.com/hoanghainh1188/aegis-code/commit/31100c86a9ded8a75c9b3dee7ff4dee18b0bd06b))
* **web:** translate user interface to English ([#299](https://github.com/hoanghainh1188/aegis-code/issues/299)) ([870c129](https://github.com/hoanghainh1188/aegis-code/commit/870c12977cbb96fdd2e24c14bc9d7068cf177df3))


### Bug Fixes

* **aci:** an edit is not refused for syntax errors the file already had ([#289](https://github.com/hoanghainh1188/aegis-code/issues/289)) ([#292](https://github.com/hoanghainh1188/aegis-code/issues/292)) ([f28be55](https://github.com/hoanghainh1188/aegis-code/commit/f28be55ada5ff7300de4db1ab455347b3ce63d89))
* **eval:** the replay answers the code graph's impact note ([#280](https://github.com/hoanghainh1188/aegis-code/issues/280)) ([#287](https://github.com/hoanghainh1188/aegis-code/issues/287)) ([804864c](https://github.com/hoanghainh1188/aegis-code/commit/804864cec8ab1ef75cf6d0cdb4b83e2b351ab315))
* **gate:** fetch the base copy's in-tree dependencies for C# and TypeScript ([#305](https://github.com/hoanghainh1188/aegis-code/issues/305)) ([d5db4b1](https://github.com/hoanghainh1188/aegis-code/commit/d5db4b17e67c27baaf7de372e7c84e53da614895))
* **lang:** Java fetch step downloads the Surefire provider the gate uses ([#288](https://github.com/hoanghainh1188/aegis-code/issues/288)) ([#302](https://github.com/hoanghainh1188/aegis-code/issues/302)) ([b89816b](https://github.com/hoanghainh1188/aegis-code/commit/b89816b37bffc9c699106b31f41038f7bba3844f))
* **lang:** registry hosts for the Go, TypeScript, Java and C# fetch steps ([#279](https://github.com/hoanghainh1188/aegis-code/issues/279)) ([#285](https://github.com/hoanghainh1188/aegis-code/issues/285)) ([098f28d](https://github.com/hoanghainh1188/aegis-code/commit/098f28d29e386b75c239ab901d33a12f17d5ab80))
* **lang:** the C# profile caches MSBuild's artifacts output ([#290](https://github.com/hoanghainh1188/aegis-code/issues/290)) ([#293](https://github.com/hoanghainh1188/aegis-code/issues/293)) ([cbd8dd2](https://github.com/hoanghainh1188/aegis-code/commit/cbd8dd2f4d072496c378836027f2a9f1b3ecc3e3))
* **lifecycle:** aegis-aci reaches the Docker daemon the gate uses ([#278](https://github.com/hoanghainh1188/aegis-code/issues/278)) ([#286](https://github.com/hoanghainh1188/aegis-code/issues/286)) ([8127307](https://github.com/hoanghainh1188/aegis-code/commit/8127307232df352ef0532619fc70f5f681e755a0))


### Documentation

* gate sandbox on Kubernetes with a Docker-in-Docker sidecar ([#264](https://github.com/hoanghainh1188/aegis-code/issues/264)) ([#282](https://github.com/hoanghainh1188/aegis-code/issues/282)) ([be42815](https://github.com/hoanghainh1188/aegis-code/commit/be42815b026c14f64942829ca2d222896232a1ca))
* on-prem runbook fixes from a run of the local-image deploy ([#300](https://github.com/hoanghainh1188/aegis-code/issues/300)) ([#301](https://github.com/hoanghainh1188/aegis-code/issues/301)) ([4990f17](https://github.com/hoanghainh1188/aegis-code/commit/4990f175d4dc72ad308b4c1136e8eafdbf4e845d))
* onboarding for newcomers — release status, product picture, reviewer guide ([#297](https://github.com/hoanghainh1188/aegis-code/issues/297)) ([#298](https://github.com/hoanghainh1188/aegis-code/issues/298)) ([7bf4564](https://github.com/hoanghainh1188/aegis-code/commit/7bf4564adae74ce0a2c00db69ecbee72e1efba17))
* **readme:** illustrate external integrations and internal crate architecture ([#318](https://github.com/hoanghainh1188/aegis-code/issues/318)) ([c6e7011](https://github.com/hoanghainh1188/aegis-code/commit/c6e70110b414abfb208f2f023da84557f8ef7d3a))
* restructure README with workflow, multi-track quickstart and operations ([#284](https://github.com/hoanghainh1188/aegis-code/issues/284)) ([7793031](https://github.com/hoanghainh1188/aegis-code/commit/7793031b87c030ac7d7a72767bd3182c1685a424))
* translate operations runbooks, ADRs, and technical specs to English ([#296](https://github.com/hoanghainh1188/aegis-code/issues/296)) ([6ac952f](https://github.com/hoanghainh1188/aegis-code/commit/6ac952f257717afb0fad9b451f7c9684dc0cb0a9)), closes [#295](https://github.com/hoanghainh1188/aegis-code/issues/295)
