use dx::TenantContext;
use dx::sqlite::Database;
use models::*;

fn main() -> dx::Result<()> {
    let mut db = Database::memory()?;
    sync_all(&mut db)?;
    let g = TenantContext::Global;

    let hr = db.insert(
        &SysRole {
            id: 0,
            code: "hr".into(),
            name: "HR".into(),
            description: None,
        },
        &g,
    )?;
    let assessor = db.insert(
        &SysRole {
            id: 0,
            code: "assessor".into(),
            name: "Assessor".into(),
            description: None,
        },
        &g,
    )?;
    let an = db.insert(
        &SysUser {
            id: 0,
            username: "an".into(),
            display_name: "Nguyen Van An".into(),
            email: None,
            is_active: true,
        },
        &g,
    )?;
    let binh = db.insert(
        &SysUser {
            id: 0,
            username: "binh".into(),
            display_name: "Tran Binh".into(),
            email: None,
            is_active: true,
        },
        &g,
    )?;
    db.insert(
        &SysUserRole {
            user_id: an,
            role_id: hr,
        },
        &g,
    )?;
    db.insert(
        &SysUserRole {
            user_id: binh,
            role_id: assessor,
        },
        &g,
    )?;

    let contract = db.insert(
        &SysView {
            id: 0,
            code: "ContractView".into(),
            name: "Contracts".into(),
            description: None,
        },
        &g,
    )?;
    let assessment = db.insert(
        &SysView {
            id: 0,
            code: "AssessmentView".into(),
            name: "Assessments".into(),
            description: None,
        },
        &g,
    )?;
    let employees = db.insert(
        &SysApi {
            id: 0,
            code: "employees.list".into(),
            method: "GET".into(),
            path: "/api/employees".into(),
        },
        &g,
    )?;

    db.insert(
        &SysViewApi {
            id: 0,
            view_id: contract,
            api_id: employees,
            fields: None,
        },
        &g,
    )?;
    db.insert(
        &SysViewApi {
            id: 0,
            view_id: assessment,
            api_id: employees,
            fields: Some("id,code,name,department".into()),
        },
        &g,
    )?;

    let role_view = |role_id, view_id, write| SysRoleView {
        id: 0,
        role_id,
        view_id,
        is_read: true,
        is_write: write,
        is_insert: write,
        is_custom: write,
        privileges_name: write.then(|| "approve,export".into()),
    };
    db.insert(&role_view(hr, contract, true), &g)?;
    db.insert(&role_view(hr, assessment, false), &g)?;
    db.insert(&role_view(assessor, assessment, false), &g)?;

    for (user, name) in [(an, "an"), (binh, "binh")] {
        for view in ["ContractView", "AssessmentView"] {
            let access = view_access(&db, user, view)?;
            let fields = readable_fields(&db, user, view, "employees.list")?;
            let salary = fields.as_ref().is_some_and(|f| f.allows("salary"));
            println!("{name:<5} {view:<15} {access:?} fields={fields:?} salary={salary}");
        }
    }
    Ok(())
}
