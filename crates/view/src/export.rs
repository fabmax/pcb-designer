//! Writing a project's outputs into its folder.

use std::path::PathBuf;

use editor_core::DocCore;
use editor_core::drc::Violation;

/// Result of [`gerber()`].
#[derive(Clone, Debug)]
pub struct GerberExport {
    /// The folder the files went into.
    pub dir: PathBuf,
    pub manifest: gerber::Manifest,
    /// Design rule violations at the time of the export.
    pub warnings: Vec<Violation>,
}

/// Export the Gerber and drill files into the project folder (see [`gerber::export`]),
/// with zones refilled and the design rules checked first. Violations don't stop the
/// export: they come back as warnings. A missing outline or an unsaved project do.
pub fn gerber(core: &mut DocCore) -> Result<GerberExport, gerber::ExportError> {
    let dir = core.path.clone().ok_or(gerber::ExportError::NotSaved)?;
    let warnings = core.run_drc().violations.clone();
    let manifest = {
        let (project, copper) = core.filled();
        gerber::export(project, copper, &dir)?
    };
    Ok(GerberExport { dir: gerber::gerber_dir(&dir), manifest, warnings })
}

/// Write the schematic as a PDF (a page per sheet, see [`crate::print`]) to
/// `<project>/output/<name>-schematic.pdf`. Returns its path; an unsaved project has
/// no folder for it.
pub fn schematic_pdf(core: &mut DocCore) -> Result<PathBuf, String> {
    let dir = core.path.clone().ok_or("save the project first: the PDF goes into its output folder")?;
    core.update_connectivity(false);
    let pdf = crate::print::schematic_pdf(core.project(), core.connectivity());
    let out = dir.join("output");
    model::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let file = out.join(format!("{}-schematic.pdf", gerber::stem(core.project())));
    model::fs::write(&file, pdf).map_err(|e| e.to_string())?;
    Ok(file)
}
