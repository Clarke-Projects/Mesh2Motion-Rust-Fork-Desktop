// Generated from exact pinned FBX source by tests/fixtures/source-material-oracle.py.
const RAW_MATERIAL_PROFILES: &[RawProfile] = &[
    RawProfile { name: "fixture-independent-material.fbx", sha256: [83, 240, 247, 229, 94, 34, 144, 73, 106, 152, 102, 192, 59, 103, 201, 123, 55, 234, 32, 98, 23, 137, 34, 191, 206, 195, 163, 218, 191, 126, 166, 94], model: 329660958, model_record: 15344, geometry: 418063912, geometry_record: 13605, geometry_edge: 19673, material_layer: 14709, mapping_offset: 14794, mapping: b"ByPolygon", reference_offset: 14843, reference: b"IndexToDirect", face_offset: 14898, slots: &[0, 1],
        materials: &[
            RawMaterial { id: 758014747, record: 15981, model_edge: 19712 },
            RawMaterial { id: 593787144, record: 17028, model_edge: 19751 },
        ],
        textures: &[
            RawTexture { id: 459126450, record: 18074, material: 758014747, property: b"DiffuseColor", material_edge: 19790, video: 748114149, video_edge: 19846 },
        ],
        videos: &[
            RawVideo { id: 748114149, record: 18543, filename: RawBlob { offset: 18803, length: 52, sha256: [89, 136, 28, 191, 54, 96, 190, 136, 172, 247, 139, 42, 245, 255, 96, 67, 211, 20, 137, 248, 148, 188, 49, 193, 175, 39, 193, 66, 71, 246, 137, 66] }, relative_filename: RawBlob { offset: 18881, length: 21, sha256: [135, 53, 245, 234, 197, 199, 192, 46, 98, 117, 90, 114, 99, 21, 225, 20, 26, 118, 82, 34, 208, 191, 30, 248, 19, 105, 250, 218, 70, 53, 163, 7] }, content: RawBlob { offset: 18936, length: 623, sha256: [127, 181, 145, 138, 194, 159, 203, 200, 183, 9, 130, 233, 23, 94, 57, 67, 115, 20, 134, 209, 216, 152, 18, 189, 212, 153, 30, 21, 55, 68, 98, 118] } },
        ]
    },
    RawProfile { name: "fixture-textured.fbx", sha256: [34, 59, 145, 38, 54, 84, 186, 19, 62, 175, 32, 47, 80, 241, 247, 11, 100, 211, 47, 79, 42, 176, 218, 204, 104, 177, 64, 239, 221, 229, 84, 199], model: 332309811, model_record: 15517, geometry: 414996747, geometry_record: 13605, geometry_edge: 18354, material_layer: 14888, mapping_offset: 14973, mapping: b"AllSame", reference_offset: 15020, reference: b"IndexToDirect", face_offset: 15075, slots: &[0],
        materials: &[
            RawMaterial { id: 540369268, record: 15975, model_edge: 18393 },
        ],
        textures: &[
            RawTexture { id: 790765012, record: 17023, material: 540369268, property: b"DiffuseColor", material_edge: 18432, video: 12212352, video_edge: 18488 },
        ],
        videos: &[
            RawVideo { id: 12212352, record: 17590, filename: RawBlob { offset: 17933, length: 136, sha256: [75, 167, 250, 107, 236, 183, 153, 108, 247, 13, 86, 51, 157, 127, 183, 124, 10, 126, 157, 162, 175, 169, 146, 165, 71, 0, 248, 228, 106, 83, 250, 80] }, relative_filename: RawBlob { offset: 18095, length: 36, sha256: [147, 55, 114, 249, 174, 38, 166, 172, 155, 164, 170, 211, 8, 90, 92, 251, 39, 59, 185, 138, 81, 156, 65, 203, 190, 190, 148, 60, 55, 41, 134, 32] }, content: RawBlob { offset: 18165, length: 75, sha256: [109, 58, 248, 40, 231, 30, 120, 133, 32, 58, 89, 231, 6, 199, 235, 219, 31, 233, 101, 196, 211, 0, 84, 18, 7, 174, 213, 142, 39, 104, 247, 189] } },
        ]
    },
    RawProfile { name: "fixture-texture-sampling.fbx", sha256: [233, 142, 104, 123, 96, 218, 241, 244, 35, 101, 236, 93, 83, 116, 78, 226, 9, 169, 78, 78, 219, 16, 158, 31, 108, 187, 28, 121, 197, 143, 215, 82], model: 329660958, model_record: 15344, geometry: 418063912, geometry_record: 13605, geometry_edge: 19835, material_layer: 14709, mapping_offset: 14794, mapping: b"ByPolygon", reference_offset: 14843, reference: b"IndexToDirect", face_offset: 14898, slots: &[0, 1],
        materials: &[
            RawMaterial { id: 758014747, record: 15981, model_edge: 19874 },
            RawMaterial { id: 593787144, record: 17028, model_edge: 19913 },
        ],
        textures: &[
            RawTexture { id: 459126450, record: 18074, material: 758014747, property: b"DiffuseColor", material_edge: 19952, video: 748114149, video_edge: 20008 },
        ],
        videos: &[
            RawVideo { id: 748114149, record: 18705, filename: RawBlob { offset: 18965, length: 52, sha256: [89, 136, 28, 191, 54, 96, 190, 136, 172, 247, 139, 42, 245, 255, 96, 67, 211, 20, 137, 248, 148, 188, 49, 193, 175, 39, 193, 66, 71, 246, 137, 66] }, relative_filename: RawBlob { offset: 19043, length: 21, sha256: [135, 53, 245, 234, 197, 199, 192, 46, 98, 117, 90, 114, 99, 21, 225, 20, 26, 118, 82, 34, 208, 191, 30, 248, 19, 105, 250, 218, 70, 53, 163, 7] }, content: RawBlob { offset: 19098, length: 623, sha256: [127, 181, 145, 138, 194, 159, 203, 200, 183, 9, 130, 233, 23, 94, 57, 67, 115, 20, 134, 209, 216, 152, 18, 189, 212, 153, 30, 21, 55, 68, 98, 118] } },
        ]
    },
    RawProfile { name: "fixture-material-variants.fbx", sha256: [75, 2, 120, 84, 235, 254, 129, 244, 169, 243, 97, 177, 115, 118, 185, 37, 13, 7, 160, 169, 15, 114, 65, 169, 128, 0, 71, 161, 209, 30, 156, 141], model: 689622543, model_record: 15305, geometry: 556032553, geometry_record: 13605, geometry_edge: 21187, material_layer: 14670, mapping_offset: 14755, mapping: b"ByPolygon", reference_offset: 14804, reference: b"IndexToDirect", face_offset: 14859, slots: &[0, 1],
        materials: &[
            RawMaterial { id: 630136205, record: 15936, model_edge: 21226 },
            RawMaterial { id: 868114140, record: 16924, model_edge: 21265 },
        ],
        textures: &[
            RawTexture { id: 849426058, record: 18177, material: 630136205, property: b"DiffuseColor", material_edge: 21304, video: 816668166, video_edge: 21475 },
            RawTexture { id: 650788786, record: 18636, material: 630136205, property: b"NormalMap", material_edge: 21360, video: 968065268, video_edge: 21514 },
            RawTexture { id: 738721227, record: 19093, material: 868114140, property: b"TransparencyFactor", material_edge: 21413, video: 760464651, video_edge: 21553 },
        ],
        videos: &[
            RawVideo { id: 816668166, record: 19545, filename: RawBlob { offset: 19783, length: 38, sha256: [147, 163, 55, 178, 242, 120, 80, 250, 151, 170, 76, 130, 212, 217, 150, 135, 227, 54, 96, 93, 222, 188, 80, 136, 172, 96, 36, 239, 206, 183, 205, 132] }, relative_filename: RawBlob { offset: 19847, length: 33, sha256: [56, 42, 70, 240, 138, 29, 1, 187, 58, 34, 51, 3, 205, 232, 186, 46, 193, 243, 203, 41, 194, 121, 30, 25, 234, 94, 100, 111, 182, 167, 185, 181] }, content: RawBlob { offset: 19914, length: 119, sha256: [94, 160, 220, 7, 128, 45, 108, 96, 175, 182, 67, 20, 207, 234, 214, 151, 124, 139, 74, 161, 120, 9, 111, 84, 47, 10, 85, 230, 80, 64, 244, 0] } },
            RawVideo { id: 968065268, record: 20071, filename: RawBlob { offset: 20309, length: 38, sha256: [89, 161, 80, 8, 66, 30, 92, 223, 241, 160, 88, 4, 172, 101, 250, 119, 184, 48, 22, 76, 20, 100, 171, 188, 143, 178, 37, 33, 236, 81, 29, 202] }, relative_filename: RawBlob { offset: 20373, length: 33, sha256: [88, 65, 22, 115, 89, 62, 2, 85, 180, 3, 134, 45, 3, 19, 238, 76, 158, 167, 194, 158, 87, 58, 175, 170, 207, 238, 28, 110, 161, 105, 193, 80] }, content: RawBlob { offset: 20440, length: 96, sha256: [219, 187, 72, 70, 124, 187, 68, 215, 4, 245, 120, 147, 116, 178, 62, 208, 102, 210, 172, 168, 172, 24, 14, 75, 247, 128, 246, 169, 181, 103, 41, 38] } },
            RawVideo { id: 760464651, record: 20574, filename: RawBlob { offset: 20814, length: 39, sha256: [108, 245, 125, 50, 123, 154, 132, 156, 251, 125, 235, 1, 88, 99, 155, 92, 79, 242, 128, 236, 90, 77, 58, 114, 84, 105, 200, 41, 16, 76, 229, 183] }, relative_filename: RawBlob { offset: 20879, length: 34, sha256: [192, 79, 196, 248, 92, 118, 102, 7, 118, 238, 92, 147, 253, 253, 55, 238, 38, 78, 50, 240, 57, 21, 103, 211, 223, 231, 99, 74, 13, 219, 16, 23] }, content: RawBlob { offset: 20947, length: 126, sha256: [194, 121, 221, 249, 15, 27, 30, 137, 102, 62, 31, 184, 178, 95, 176, 78, 219, 61, 251, 147, 114, 204, 190, 225, 214, 197, 53, 169, 104, 203, 18, 168] } },
        ]
    },
    RawProfile { name: "fixture-extended-texture-transform-shared.fbx", sha256: [164, 62, 52, 252, 171, 154, 85, 11, 57, 124, 118, 237, 173, 172, 169, 153, 184, 97, 232, 148, 193, 14, 57, 241, 246, 203, 51, 140, 214, 82, 76, 163], model: 466958627, model_record: 15344, geometry: 264995372, geometry_record: 13605, geometry_edge: 21156, material_layer: 14709, mapping_offset: 14794, mapping: b"ByPolygon", reference_offset: 14843, reference: b"IndexToDirect", face_offset: 14898, slots: &[0, 1],
        materials: &[
            RawMaterial { id: 720541840, record: 15981, model_edge: 21195 },
            RawMaterial { id: 941232336, record: 17028, model_edge: 21234 },
        ],
        textures: &[
            RawTexture { id: 339800721, record: 18074, material: 720541840, property: b"DiffuseColor", material_edge: 21273, video: 297873410, video_edge: 21387 },
            RawTexture { id: 155769979, record: 19041, material: 941232336, property: b"SpecularFactor", material_edge: 21329, video: 297873410, video_edge: 21426 },
        ],
        videos: &[
            RawVideo { id: 297873410, record: 19900, filename: RawBlob { offset: 20201, length: 93, sha256: [172, 8, 152, 109, 202, 54, 50, 72, 37, 159, 5, 99, 27, 84, 242, 221, 242, 206, 152, 78, 185, 64, 79, 183, 146, 24, 182, 153, 57, 142, 45, 255] }, relative_filename: RawBlob { offset: 20320, length: 65, sha256: [111, 148, 100, 96, 191, 63, 148, 1, 176, 154, 180, 152, 90, 48, 128, 122, 122, 167, 12, 116, 75, 41, 188, 111, 237, 87, 136, 18, 212, 62, 138, 22] }, content: RawBlob { offset: 20419, length: 623, sha256: [127, 181, 145, 138, 194, 159, 203, 200, 183, 9, 130, 233, 23, 94, 57, 67, 115, 20, 134, 209, 216, 152, 18, 189, 212, 153, 30, 21, 55, 68, 98, 118] } },
        ]
    },
    RawProfile { name: "fixture-extended-texture-distinct-video-identity.fbx", sha256: [166, 159, 127, 241, 171, 85, 228, 94, 186, 152, 253, 135, 103, 217, 130, 99, 25, 169, 73, 44, 207, 151, 127, 80, 217, 12, 51, 98, 12, 152, 250, 167], model: 466958627, model_record: 15344, geometry: 264995372, geometry_record: 13605, geometry_edge: 22336, material_layer: 14709, mapping_offset: 14794, mapping: b"ByPolygon", reference_offset: 14843, reference: b"IndexToDirect", face_offset: 14898, slots: &[0, 1],
        materials: &[
            RawMaterial { id: 720541840, record: 15981, model_edge: 22375 },
            RawMaterial { id: 941232336, record: 17028, model_edge: 22414 },
        ],
        textures: &[
            RawTexture { id: 339800721, record: 18074, material: 720541840, property: b"DiffuseColor", material_edge: 22453, video: 297873410, video_edge: 22567 },
            RawTexture { id: 155769979, record: 19041, material: 941232336, property: b"SpecularFactor", material_edge: 22509, video: 941232337, video_edge: 22606 },
        ],
        videos: &[
            RawVideo { id: 297873410, record: 19900, filename: RawBlob { offset: 20201, length: 93, sha256: [172, 8, 152, 109, 202, 54, 50, 72, 37, 159, 5, 99, 27, 84, 242, 221, 242, 206, 152, 78, 185, 64, 79, 183, 146, 24, 182, 153, 57, 142, 45, 255] }, relative_filename: RawBlob { offset: 20320, length: 65, sha256: [111, 148, 100, 96, 191, 63, 148, 1, 176, 154, 180, 152, 90, 48, 128, 122, 122, 167, 12, 116, 75, 41, 188, 111, 237, 87, 136, 18, 212, 62, 138, 22] }, content: RawBlob { offset: 20419, length: 623, sha256: [127, 181, 145, 138, 194, 159, 203, 200, 183, 9, 130, 233, 23, 94, 57, 67, 115, 20, 134, 209, 216, 152, 18, 189, 212, 153, 30, 21, 55, 68, 98, 118] } },
            RawVideo { id: 941232337, record: 21080, filename: RawBlob { offset: 21381, length: 93, sha256: [172, 8, 152, 109, 202, 54, 50, 72, 37, 159, 5, 99, 27, 84, 242, 221, 242, 206, 152, 78, 185, 64, 79, 183, 146, 24, 182, 153, 57, 142, 45, 255] }, relative_filename: RawBlob { offset: 21500, length: 65, sha256: [111, 148, 100, 96, 191, 63, 148, 1, 176, 154, 180, 152, 90, 48, 128, 122, 122, 167, 12, 116, 75, 41, 188, 111, 237, 87, 136, 18, 212, 62, 138, 22] }, content: RawBlob { offset: 21599, length: 623, sha256: [127, 181, 145, 138, 194, 159, 203, 200, 183, 9, 130, 233, 23, 94, 57, 67, 115, 20, 134, 209, 216, 152, 18, 189, 212, 153, 30, 21, 55, 68, 98, 118] } },
        ]
    },
    RawProfile { name: "fixture-extended-texture-multi-uv.fbx", sha256: [239, 120, 214, 251, 164, 136, 231, 201, 94, 1, 162, 47, 40, 1, 147, 26, 38, 17, 66, 35, 190, 41, 199, 233, 229, 218, 174, 226, 36, 169, 109, 39], model: 466958627, model_record: 15898, geometry: 264995372, geometry_record: 13605, geometry_edge: 21655, material_layer: 15100, mapping_offset: 15185, mapping: b"ByPolygon", reference_offset: 15234, reference: b"IndexToDirect", face_offset: 15289, slots: &[0, 1],
        materials: &[
            RawMaterial { id: 720541840, record: 16535, model_edge: 21694 },
            RawMaterial { id: 941232336, record: 17582, model_edge: 21733 },
        ],
        textures: &[
            RawTexture { id: 339800721, record: 18628, material: 720541840, property: b"DiffuseColor", material_edge: 21772, video: 297873410, video_edge: 21886 },
            RawTexture { id: 155769979, record: 19580, material: 941232336, property: b"SpecularFactor", material_edge: 21828, video: 297873410, video_edge: 21925 },
        ],
        videos: &[
            RawVideo { id: 297873410, record: 20423, filename: RawBlob { offset: 20716, length: 85, sha256: [38, 159, 165, 143, 78, 56, 44, 130, 180, 243, 140, 191, 41, 176, 140, 255, 252, 136, 24, 58, 94, 82, 23, 176, 71, 134, 242, 50, 152, 26, 62, 19] }, relative_filename: RawBlob { offset: 20827, length: 57, sha256: [190, 154, 41, 213, 106, 69, 26, 170, 168, 157, 69, 69, 3, 114, 192, 55, 8, 87, 253, 14, 37, 98, 72, 55, 112, 235, 122, 55, 114, 150, 34, 233] }, content: RawBlob { offset: 20918, length: 623, sha256: [127, 181, 145, 138, 194, 159, 203, 200, 183, 9, 130, 233, 23, 94, 57, 67, 115, 20, 134, 209, 216, 152, 18, 189, 212, 153, 30, 21, 55, 68, 98, 118] } },
        ]
    },
];
