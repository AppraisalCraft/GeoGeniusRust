use super::points::Points;
use crate::Context;
use crate::output::{Failure, json};
use clap::{Args, Subcommand};
use geogenius::geom::overlay::RelationType;
use geogenius::ids::ReleaseId;
use geogenius::read::{CodeOptions, Filter, Limit, ResolveInput, TraverseOptions};

#[derive(Subcommand)]
pub enum Query {
    /// The areas that contain a point
    Point {
        #[command(flatten)]
        at: At,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// The areas that each row of a CSV file is in, added to it as columns
    Points(Points),
    /// The areas near a point, nearest first
    Near {
        #[command(flatten)]
        at: At,
        #[arg(long, value_name = "METRES", allow_negative_numbers = true)]
        radius_m: f64,
        #[command(flatten)]
        limit: LimitArgs,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// The areas with a code
    Code {
        /// The kind of code, such as fips
        #[arg(long, value_name = "TYPE")]
        code_type: String,
        #[arg(long)]
        value: String,
        /// Only areas below this one
        #[arg(long, value_name = "AREA_KEY")]
        parent: Option<String>,
        /// How many levels below the parent
        #[arg(long, value_name = "N", requires = "parent")]
        parent_depth: Option<u32>,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// The areas with a name like this, best first
    Search {
        text: String,
        #[command(flatten)]
        limit: LimitArgs,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// The areas below an area
    Children {
        area_key: String,
        #[command(flatten)]
        relations: Relations,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// The areas above an area
    Ancestors {
        area_key: String,
        #[command(flatten)]
        relations: Relations,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// The areas directly above and below an area
    Related {
        area_key: String,
        #[command(flatten)]
        classes: Classes,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// Try one kind of read after another until one finds something
    Resolve {
        /// What is known: lon, lat, code_type, code_value, name, parent_area_key, radius_m and
        /// strategies (containment, code, name, proximity)
        #[arg(long, value_name = "JSON")]
        input: String,
        #[command(flatten)]
        filter: FilterArgs,
    },
}

#[derive(Args)]
pub struct At {
    #[arg(long, allow_negative_numbers = true)]
    lon: f64,
    #[arg(long, allow_negative_numbers = true)]
    lat: f64,
}

#[derive(Args)]
pub struct LimitArgs {
    /// The most areas to return
    #[arg(long, value_name = "N", conflicts_with = "no_limit")]
    limit: Option<u32>,
    /// Return every area found
    #[arg(long)]
    no_limit: bool,
}

#[derive(Args)]
pub struct Classes {
    /// Follow only relations of this class: contains, mostly_contains or overlaps. Can be repeated
    #[arg(long, value_name = "CLASS")]
    classification: Vec<RelationType>,
}

#[derive(Args)]
pub struct Relations {
    /// How many levels to go
    #[arg(long, value_name = "N")]
    depth: Option<u32>,
    #[command(flatten)]
    classes: Classes,
}

#[derive(Args)]
pub struct FilterArgs {
    /// Only this collection. Can be repeated
    #[arg(long, value_name = "KEY")]
    collection: Vec<String>,
    /// Only this type of area. Can be repeated
    #[arg(long = "type", value_name = "AREA_TYPE")]
    area_type: Vec<String>,
    /// Read this completed release instead of the published ones
    #[arg(long, value_name = "ID")]
    release_id: Option<ReleaseId>,
    /// Also return areas that are no longer in use
    #[arg(long)]
    include_retired: bool,
}

impl From<LimitArgs> for Limit {
    fn from(args: LimitArgs) -> Limit {
        match (args.no_limit, args.limit) {
            (true, _) => Limit::None,
            (false, Some(limit)) => Limit::At(limit),
            (false, None) => Limit::default(),
        }
    }
}

impl From<Relations> for TraverseOptions {
    fn from(args: Relations) -> TraverseOptions {
        let defaults = TraverseOptions::default();
        TraverseOptions {
            classifications: args.classes.classification,
            max_depth: args.depth.unwrap_or(defaults.max_depth),
        }
    }
}

impl From<FilterArgs> for Filter {
    fn from(args: FilterArgs) -> Filter {
        Filter {
            collections: args.collection,
            types: args.area_type,
            release: args.release_id,
            include_retired: args.include_retired,
        }
    }
}

impl Query {
    pub fn run(self, ctx: &Context) -> Result<(), Failure> {
        let snapshot = ctx.inspect()?.snapshot()?;
        let found = match self {
            Query::Point { at, filter } => snapshot.areas_for_point(at.lon, at.lat, &filter.into()),
            Query::Points(points) => return points.run(ctx, &snapshot),
            Query::Near {
                at,
                radius_m,
                limit,
                filter,
            } => snapshot.areas_near(at.lon, at.lat, radius_m, limit.into(), &filter.into()),
            Query::Code {
                code_type,
                value,
                parent,
                parent_depth,
                filter,
            } => {
                let defaults = CodeOptions::default();
                let options = CodeOptions {
                    parent_area_key: parent,
                    parent_max_depth: parent_depth.unwrap_or(defaults.parent_max_depth),
                };
                snapshot.areas_by_code(&code_type, &value, &options, &filter.into())
            }
            Query::Search {
                text,
                limit,
                filter,
            } => snapshot.search_areas(&text, limit.into(), &filter.into()),
            Query::Children {
                area_key,
                relations,
                filter,
            } => snapshot.children_of(&area_key, &relations.into(), &filter.into()),
            Query::Ancestors {
                area_key,
                relations,
                filter,
            } => snapshot.ancestors_of(&area_key, &relations.into(), &filter.into()),
            Query::Related {
                area_key,
                classes,
                filter,
            } => snapshot.related_areas(&area_key, &classes.classification, &filter.into()),
            Query::Resolve { input, filter } => {
                let input: ResolveInput = serde_json::from_str(&input)
                    .map_err(|error| Failure::usage(format!("--input: {error}")))?;
                snapshot.resolve(&input, &filter.into())
            }
        }?;
        json(&found)
    }
}
