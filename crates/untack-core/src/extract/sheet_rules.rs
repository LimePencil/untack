//! SpreadsheetML data validation and its source evidence.
//! Nothing in this module evaluates formulas, validates input, or renders styles.

use super::*;

const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";
const XR: &str = "http://schemas.microsoft.com/office/spreadsheetml/2014/revision";

fn rule_child(parent: &XmlNode, child: &XmlNode) -> bool {
    if parent.namespace() == Some(X14) {
        child.namespace() == Some(X14)
    } else {
        spreadsheet(child)
    }
}

fn rule_children<'a>(parent: &'a XmlNode, local: &str) -> Vec<&'a XmlNode> {
    parent
        .children
        .iter()
        .filter(|child| rule_child(parent, child) && child.local_name() == local)
        .collect()
}

fn namespace_singleton<'a>(
    parent: &'a XmlNode,
    namespace: &str,
    local: &str,
) -> Result<Option<&'a XmlNode>, PackageError> {
    let mut nodes = parent
        .children
        .iter()
        .filter(|child| child.is(namespace, local));
    let first = nodes.next();
    if nodes.next().is_some() {
        return Err(malformed(format!(
            "duplicate {{{namespace}}}{local} element"
        )));
    }
    Ok(first)
}

fn xm_formula(node: &XmlNode, budget: &mut Budget<'_>) -> Result<Option<String>, PackageError> {
    namespace_singleton(node, XM, "f")?
        .map(|formula| {
            budget.metadata_item()?;
            copied(&formula.text, budget)
        })
        .transpose()
}

fn source_element(node: &XmlNode, budget: &mut Budget<'_>) -> Result<RuleXmlElement, PackageError> {
    budget.metadata_item()?;
    let mut nested = Vec::new();
    for child in &node.children {
        nested.push(source_element(child, budget)?);
    }
    Ok(RuleXmlElement {
        namespace: copied_option(node.namespace(), budget)?,
        name: copied(node.local_name(), budget)?,
        attributes: counted_attributes(node, budget)?,
        text: copied(&node.text, budget)?,
        children: nested,
    })
}

fn references(node: &XmlNode, budget: &mut Budget<'_>) -> Result<RuleRanges, PackageError> {
    let lexical = if node.namespace() == Some(X14) {
        namespace_singleton(node, XM, "sqref")?.map(|n| n.text.as_str())
    } else {
        node.attr("sqref")
    };
    let mut result = RuleRanges {
        sqref: copied_option(lexical, budget)?,
        ranges: Vec::new(),
        invalid_references: Vec::new(),
    };
    if let Some(value) = lexical {
        // ST_Sqref is an XML Schema list, whose whitespace is exactly S.
        for token in value
            .split([' ', '\t', '\r', '\n'])
            .filter(|v| !v.is_empty())
        {
            budget.metadata_item()?;
            match token.parse() {
                Ok(range) => result.ranges.push(range),
                Err(_) => result.invalid_references.push(copied(token, budget)?),
            }
        }
    }
    Ok(result)
}

fn other_elements(
    node: &XmlNode,
    supported: &[&str],
    budget: &mut Budget<'_>,
) -> Result<Vec<RuleXmlElement>, PackageError> {
    node.children
        .iter()
        .filter(|child| {
            let recognized_namespace = rule_child(node, child)
                || (node.namespace() == Some(X14) && child.namespace() == Some(XM));
            !recognized_namespace || !supported.contains(&child.local_name())
        })
        .map(|child| source_element(child, budget))
        .collect()
}

fn formula(
    node: &XmlNode,
    name: &str,
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    if node.namespace() == Some(X14) {
        return namespace_singleton(node, X14, name)?
            .map(|wrapper| xm_formula(wrapper, budget))
            .transpose()
            .map(Option::flatten);
    }
    singleton(node, name)?
        .map(|node| {
            budget.metadata_item()?;
            copied(&node.text, budget)
        })
        .transpose()
}

fn validation(node: &XmlNode, budget: &mut Budget<'_>) -> Result<DataValidation, PackageError> {
    budget.metadata_item()?;
    Ok(DataValidation {
        binary_additional_sources: Vec::new(),
        binary_source: None,
        binary_formula1: None,
        binary_formula2: None,
        references: references(node, budget)?,
        validation_type: copied_option(node.attr("type"), budget)?,
        operator: copied_option(node.attr("operator"), budget)?,
        error_style: copied_option(node.attr("errorStyle"), budget)?,
        ime_mode: copied_option(node.attr("imeMode"), budget)?,
        allow_blank: optional_bool(node, "allowBlank")?,
        show_drop_down: optional_bool(node, "showDropDown")?,
        show_input_message: optional_bool(node, "showInputMessage")?,
        show_error_message: optional_bool(node, "showErrorMessage")?,
        error_title: copied_option(node.attr("errorTitle"), budget)?,
        error: copied_option(node.attr("error"), budget)?,
        prompt_title: copied_option(node.attr("promptTitle"), budget)?,
        prompt: copied_option(node.attr("prompt"), budget)?,
        formula1: formula(node, "formula1", budget)?,
        formula2: formula(node, "formula2", budget)?,
        attributes: counted_attributes(node, budget)?,
        other_elements: other_elements(
            node,
            if node.namespace() == Some(X14) {
                &["sqref"]
            } else {
                &["formula1", "formula2"]
            },
            budget,
        )?,
    })
}

/// Standard and recognized Office 2010 rules remain separate physical records.
/// Explicit source-ID links distinguish extensions from standard fallbacks.
pub(super) fn extract(
    root: &XmlNode,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    if let Some(node) = singleton(root, "dataValidations")? {
        budget.metadata_item()?;
        let mut rules = Vec::new();
        for rule in children(node, "dataValidation") {
            rules.push(validation(rule, budget)?);
        }
        count_hint(
            node,
            rules.len(),
            &sheet.part,
            budget,
            &mut sheet.diagnostics,
        )?;
        sheet.data_validations = Some(DataValidations {
            binary_additional_sources: Vec::new(),
            binary_source: None,
            source_part: copied(&sheet.part, budget)?,
            disable_prompts: optional_bool(node, "disablePrompts")?,
            x_window: optional_uint(node, "xWindow")?,
            y_window: optional_uint(node, "yWindow")?,
            declared_count: optional_uint(node, "count")?,
            attributes: counted_attributes(node, budget)?,
            rules,
            other_elements: other_elements(node, &["dataValidation"], budget)?,
        });
        mark(features, "data_validation", &sheet.part, false);
    }
    extensions(root, sheet, budget, features)?;
    Ok(())
}

fn normalized_id(value: &str) -> String {
    scalar_text(value).to_ascii_lowercase()
}

fn validation_extension(
    node: &XmlNode,
    uri: Option<&str>,
    sheet: &mut Sheet,
    ids: &BTreeMap<String, Vec<u32>>,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    budget.metadata_item()?;
    let mut rules = Vec::new();
    let mut rule_metadata = Vec::new();
    for child in rule_children(node, "dataValidation") {
        budget.metadata_item()?;
        let source_uid = copied_option(child.attr_ns(XR, "uid"), budget)?;
        let mut standard_fallbacks = Vec::new();
        if let Some(uid) = source_uid
            .as_ref()
            .filter(|uid| !scalar_text(uid).is_empty())
        {
            if let Some(matches) = ids.get(&normalized_id(uid)) {
                for index in matches {
                    budget.metadata_item()?;
                    standard_fallbacks.push(*index);
                }
            }
        }
        rule_metadata.push(DataValidationExtensionMetadata {
            source_uid,
            standard_fallbacks,
        });
        rules.push(validation(child, budget)?);
    }
    count_hint(
        node,
        rules.len(),
        &sheet.part,
        budget,
        &mut sheet.diagnostics,
    )?;
    sheet
        .data_validation_extensions
        .push(DataValidationsExtension {
            source_namespace: copied(X14, budget)?,
            extension_uri: copied_option(uri, budget)?,
            validations: DataValidations {
                binary_source: None,
                binary_additional_sources: Vec::new(),
                source_part: copied(&sheet.part, budget)?,
                disable_prompts: optional_bool(node, "disablePrompts")?,
                x_window: optional_uint(node, "xWindow")?,
                y_window: optional_uint(node, "yWindow")?,
                declared_count: optional_uint(node, "count")?,
                attributes: counted_attributes(node, budget)?,
                rules,
                other_elements: other_elements(node, &["dataValidation"], budget)?,
            },
            rule_metadata,
        });
    mark(features, "data_validation", &sheet.part, false);
    mark(features, "data_validation_extensions", &sheet.part, false);
    Ok(())
}

fn extension_payload(
    node: &XmlNode,
    uri: Option<&str>,
    sheet: &mut Sheet,
    validation_ids: &BTreeMap<String, Vec<u32>>,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    if node.is(X14, "dataValidations") {
        validation_extension(node, uri, sheet, validation_ids, budget, features)?;
    }
    Ok(())
}

fn extensions(
    root: &XmlNode,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    let mut validation_ids = BTreeMap::<String, Vec<u32>>::new();
    if let Some(standard) = &sheet.data_validations {
        let uid_key = format!("{{{XR}}}uid");
        for (index, rule) in standard.rules.iter().enumerate() {
            budget.check_time()?;
            if let Some(uid) = rule
                .attributes
                .get(&uid_key)
                .filter(|uid| !scalar_text(uid).is_empty())
            {
                validation_ids.entry(normalized_id(uid)).or_default().push(
                    u32::try_from(index)
                        .map_err(|_| malformed("validation rule index overflow"))?,
                );
            }
        }
    }
    for child in &root.children {
        budget.check_time()?;
        if spreadsheet(child) && child.local_name() == "extLst" {
            for extension in children(child, "ext") {
                for payload in &extension.children {
                    extension_payload(
                        payload,
                        extension.attr("uri"),
                        sheet,
                        &validation_ids,
                        budget,
                        features,
                    )?;
                }
            }
        } else {
            // Effective MC choices may expose a recognized extension payload
            // directly. It still retains its own namespace and physical group.
            extension_payload(child, None, sheet, &validation_ids, budget, features)?;
        }
    }
    Ok(())
}
