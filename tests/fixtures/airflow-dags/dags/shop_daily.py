"""Builds the shop warehouse every night (#726 fixture)."""

from datetime import datetime

from airflow.providers.standard.operators.bash import BashOperator
from airflow.providers.standard.operators.empty import EmptyOperator
from airflow.sdk import DAG

with DAG(
    dag_id="shop_daily",
    start_date=datetime(2026, 1, 1),
    schedule="@daily",
    catchup=False,
    tags=["shop"],
) as dag:
    start = EmptyOperator(task_id="start")
    build = BashOperator(task_id="dbt_build", bash_command="dbt build --profiles-dir .")
    done = EmptyOperator(task_id="done")

    start >> build >> done
