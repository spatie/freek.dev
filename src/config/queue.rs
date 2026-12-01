use laravel::config::{
    Config,
    queue::{ConnectionConfig, FailedJobs},
};

pub fn configure(config: &mut Config) {
    // PHP job payloads and integer dates are not native queue records.
    for connection in config.queue.connections.values_mut() {
        if let ConnectionConfig::Database(connection) = connection {
            connection.table = "rust_jobs".into();
        }
    }
    if let FailedJobs::Database(failed) = &mut config.queue.failed {
        failed.table = "rust_failed_jobs".into();
    }
    config.queue.batches.table = "rust_job_batches".into();
    config.queue.batches.jobs_table = "rust_job_batch_jobs".into();
}
