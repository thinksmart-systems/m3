//! Stdio `aP` [`FileServer`] transport for standalone Alan Quartermaster (`q`) integration.
//!
//! Serves [`M3WorkbenchFs`] over framed stdin/stdout using [`alan_ap::export_file_server`] so
//! canonical `alan` can mount `/mnt/m3` whether or not `M3.app` is running.

use std::sync::Arc;

use alan_ap::FileServer;
use anyhow::{Context, Result};
use tokio::io::{AsyncBufRead, AsyncWrite, BufReader};

use super::{M3FsWritePolicy, M3WorkbenchFs};
use crate::store::WorkspacePaths;

/// Serves [`M3WorkbenchFs`] over an arbitrary framed `aP` async reader/writer pair.
pub async fn serve_stream<R, W>(
    paths: WorkspacePaths,
    write_policy: M3FsWritePolicy,
    reader: R,
    writer: W,
) -> Result<()>
where
    R: AsyncBufRead + Send + Unpin + 'static,
    W: AsyncWrite + Unpin,
{
    let server: Arc<dyn FileServer> = Arc::new(M3WorkbenchFs::new_with_policy(paths, write_policy));
    alan_ap::export_file_server(server, reader, writer)
        .await
        .context("export M3WorkbenchFs over aP stream")
}

/// Runs the blocking stdio `aP` FileServer loop on `stdin`/`stdout` until EOF.
pub fn serve_stdio_blocking(paths: WorkspacePaths, write_policy: M3FsWritePolicy) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("build tokio runtime for m3 fileserver")?;
    rt.block_on(async move {
        let reader = BufReader::new(tokio::io::stdin());
        let writer = tokio::io::stdout();
        serve_stream(paths, write_policy, reader, writer).await
    })
}
