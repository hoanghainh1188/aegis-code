"""Every DAG file imports, and the nightly DAG keeps its shape."""

from airflow.models.dagbag import DagBag


def bag():
    return DagBag(dag_folder="dags", include_examples=False)


def test_no_import_errors():
    assert bag().import_errors == {}


def test_shop_daily_runs_dbt_between_start_and_done():
    # `get_dag` reads the metadata DB in Airflow 3; `dags` needs none.
    dag = bag().dags.get("shop_daily")
    assert dag is not None
    assert [t.task_id for t in dag.topological_sort()] == ["start", "dbt_build", "done"]
