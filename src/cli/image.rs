use clap::{Args, ValueEnum};
use std::path::PathBuf;

#[cfg(with_handlers)]
use crate::error::Result;
#[cfg(with_handlers)]
use crate::operations::image::{ImageFormat, ImageRequest, ImageTools, execute_image};

#[derive(Copy, Clone, Debug, Eq, PartialEq, ValueEnum)]
pub enum ImageFormatArg {
    /// A squashfs of the launched root filesystem.
    Squashfs,
    /// A hybrid BIOS/UEFI ISO with the squashfs, kernel, initramfs, and GRUB.
    Iso,
}

#[derive(Args, Debug)]
pub struct ImageArgs {
    /// Launched staging root to package (must contain var/lib/wright/system.toml).
    #[arg(long, required = true, value_name = "DIR")]
    pub root: PathBuf,

    /// Output image path.
    #[arg(long, required = true, value_name = "FILE")]
    pub output: PathBuf,

    /// Image format.
    #[arg(long, value_enum, default_value_t = ImageFormatArg::Iso)]
    pub format: ImageFormatArg,

    /// Volume label used by the ISO and the default live-boot command line.
    #[arg(long, default_value = "WRIGHT_LIVE", value_name = "LABEL")]
    pub label: String,

    /// Keep parts/store/source/ledger/workshop directories in the image.
    #[arg(long)]
    pub keep_build_state: bool,

    /// Write the image manifest here instead of `<output>.wright-image.toml`.
    #[arg(long, value_name = "FILE")]
    pub manifest: Option<PathBuf>,

    /// Preview the tool invocations without building anything.
    #[arg(long, short = 'n')]
    pub dry_run: bool,

    /// Replace an existing output file.
    #[arg(long, short = 'f')]
    pub force: bool,

    /// mksquashfs executable.
    #[arg(long, hide = true, default_value = "mksquashfs")]
    pub mksquashfs: PathBuf,

    /// grub-mkrescue executable.
    #[arg(long, hide = true, default_value = "grub-mkrescue")]
    pub grub_mkrescue: PathBuf,
}

#[cfg(with_handlers)]
pub async fn run(args: ImageArgs) -> Result<()> {
    let format = match args.format {
        ImageFormatArg::Squashfs => ImageFormat::Squashfs,
        ImageFormatArg::Iso => ImageFormat::Iso,
    };
    let outcome = execute_image(ImageRequest {
        root: args.root,
        output: args.output,
        format,
        label: args.label,
        keep_build_state: args.keep_build_state,
        manifest: args.manifest,
        dry_run: args.dry_run,
        force: args.force,
        tools: ImageTools {
            mksquashfs: args.mksquashfs,
            grub_mkrescue: args.grub_mkrescue,
        },
    })
    .await?;
    if !args.dry_run {
        crate::cli_output!(
            "image {} ({} bytes, sha256 {})",
            outcome.output.display(),
            outcome.bytes,
            outcome.sha256
        );
        crate::cli_output!("manifest {}", outcome.manifest.display());
    }
    Ok(())
}
