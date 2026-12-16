// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { createOperationUuid } from "@myoxus/core/utils/uuid";

export type BpmnStarterTemplateId = "approval" | "escalation" | "lanes";

export interface BpmnStarterTemplateDefinition {
  readonly id: BpmnStarterTemplateId;
  readonly labelKey:
    | "com.myoxus.editor.bpmn.template.approval"
    | "com.myoxus.editor.bpmn.template.escalation"
    | "com.myoxus.editor.bpmn.template.lanes";
}

export const BPMN_STARTER_TEMPLATES: readonly BpmnStarterTemplateDefinition[] =
  [
    {
      id: "approval",
      labelKey: "com.myoxus.editor.bpmn.template.approval",
    },
    {
      id: "escalation",
      labelKey: "com.myoxus.editor.bpmn.template.escalation",
    },
    {
      id: "lanes",
      labelKey: "com.myoxus.editor.bpmn.template.lanes",
    },
  ];

function freshId(prefix: string): string {
  return `${prefix}_${createOperationUuid().replace(/[^a-zA-Z0-9_-]/g, "")}`;
}

function xmlEscape(text: string): string {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function shapeXml(
  bpmnElement: string,
  bounds: { x: number; y: number; width: number; height: number },
  extraAttrs = "",
): string {
  const attrs = extraAttrs ? ` ${extraAttrs}` : "";
  return `      <bpmndi:BPMNShape id="${freshId("Shape")}" bpmnElement="${bpmnElement}"${attrs}>
        <dc:Bounds x="${bounds.x}" y="${bounds.y}" width="${bounds.width}" height="${bounds.height}" />
      </bpmndi:BPMNShape>`;
}

function edgeXml(
  bpmnElement: string,
  points: ReadonlyArray<readonly [number, number]>,
): string {
  const waypoints = points
    .map(([x, y]) => `        <di:waypoint x="${x}" y="${y}" />`)
    .join("\n");
  return `      <bpmndi:BPMNEdge id="${freshId("Edge")}" bpmnElement="${bpmnElement}">
${waypoints}
      </bpmndi:BPMNEdge>`;
}

function wrapProcess(
  processName: string,
  processBody: string,
  diagramElements: string,
): string {
  const definitionsId = freshId("Definitions");
  const processId = freshId("Process");
  const diagramId = freshId("Diagram");
  const planeId = freshId("Plane");
  return `<?xml version="1.0" encoding="UTF-8"?>
<definitions id="${definitionsId}" targetNamespace="urn:myoxus:bpmn" xmlns="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI" xmlns:dc="http://www.omg.org/spec/DD/20100524/DC" xmlns:di="http://www.omg.org/spec/DD/20100524/DI">
  <process id="${processId}" name="${xmlEscape(processName)}" isExecutable="false">
${processBody}
  </process>
  <bpmndi:BPMNDiagram id="${diagramId}">
    <bpmndi:BPMNPlane id="${planeId}" bpmnElement="${processId}">
${diagramElements}
    </bpmndi:BPMNPlane>
  </bpmndi:BPMNDiagram>
</definitions>
`;
}

/**
 * Generates a fresh, standards-compliant BPMN 2.0 XML starter template with
 * complete BPMN DI geometry and unique element IDs.
 */
export function buildBpmnStarterTemplateXml(
  templateId: BpmnStarterTemplateId,
): string {
  switch (templateId) {
    case "approval": {
      const start = freshId("Start");
      const submit = freshId("Task");
      const review = freshId("Task");
      const decision = freshId("Gateway");
      const publish = freshId("Task");
      const revise = freshId("Task");
      const endApproved = freshId("End");
      const endRevised = freshId("End");
      const f1 = freshId("Flow");
      const f2 = freshId("Flow");
      const f3 = freshId("Flow");
      const f4 = freshId("Flow");
      const f5 = freshId("Flow");
      const f6 = freshId("Flow");
      const f7 = freshId("Flow");

      const body = [
        `    <startEvent id="${start}" name="Request received" />`,
        `    <userTask id="${submit}" name="Prepare proposal" />`,
        `    <userTask id="${review}" name="Review proposal" />`,
        `    <exclusiveGateway id="${decision}" name="Approved?" />`,
        `    <serviceTask id="${publish}" name="Publish &amp; notify" />`,
        `    <userTask id="${revise}" name="Request revisions" />`,
        `    <endEvent id="${endApproved}" name="Published" />`,
        `    <endEvent id="${endRevised}" name="Returned" />`,
        `    <sequenceFlow id="${f1}" sourceRef="${start}" targetRef="${submit}" />`,
        `    <sequenceFlow id="${f2}" sourceRef="${submit}" targetRef="${review}" />`,
        `    <sequenceFlow id="${f3}" sourceRef="${review}" targetRef="${decision}" />`,
        `    <sequenceFlow id="${f4}" name="Yes" sourceRef="${decision}" targetRef="${publish}" />`,
        `    <sequenceFlow id="${f5}" name="No" sourceRef="${decision}" targetRef="${revise}" />`,
        `    <sequenceFlow id="${f6}" sourceRef="${publish}" targetRef="${endApproved}" />`,
        `    <sequenceFlow id="${f7}" sourceRef="${revise}" targetRef="${endRevised}" />`,
      ].join("\n");

      const di = [
        shapeXml(start, { x: 80, y: 180, width: 60, height: 60 }),
        shapeXml(submit, { x: 200, y: 160, width: 180, height: 100 }),
        shapeXml(review, { x: 440, y: 160, width: 180, height: 100 }),
        shapeXml(
          decision,
          { x: 680, y: 180, width: 60, height: 60 },
          'isMarkerVisible="true"',
        ),
        shapeXml(publish, { x: 840, y: 80, width: 180, height: 100 }),
        shapeXml(revise, { x: 840, y: 240, width: 180, height: 100 }),
        shapeXml(endApproved, { x: 1080, y: 100, width: 60, height: 60 }),
        shapeXml(endRevised, { x: 1080, y: 260, width: 60, height: 60 }),
        edgeXml(f1, [
          [140, 210],
          [200, 210],
        ]),
        edgeXml(f2, [
          [380, 210],
          [440, 210],
        ]),
        edgeXml(f3, [
          [620, 210],
          [680, 210],
        ]),
        edgeXml(f4, [
          [710, 180],
          [710, 130],
          [840, 130],
        ]),
        edgeXml(f5, [
          [740, 210],
          [780, 210],
          [780, 290],
          [840, 290],
        ]),
        edgeXml(f6, [
          [1020, 130],
          [1080, 130],
        ]),
        edgeXml(f7, [
          [1020, 290],
          [1080, 290],
        ]),
      ].join("\n");

      return wrapProcess("Approval workflow", body, di);
    }

    case "escalation": {
      const start = freshId("Start");
      const triage = freshId("Task");
      const slaTimer = freshId("Boundary");
      const timerDef = freshId("Timer");
      const durationId = freshId("Duration");
      const resolve = freshId("Task");
      const escalate = freshId("Task");
      const endResolved = freshId("End");
      const endEscalated = freshId("End");
      const f1 = freshId("Flow");
      const f2 = freshId("Flow");
      const f3 = freshId("Flow");
      const f4 = freshId("Flow");
      const f5 = freshId("Flow");

      const body = [
        `    <startEvent id="${start}" name="Ticket opened" />`,
        `    <userTask id="${triage}" name="Triage &amp; diagnose" />`,
        `    <boundaryEvent id="${slaTimer}" name="SLA breach" attachedToRef="${triage}" cancelActivity="true">`,
        `      <timerEventDefinition id="${timerDef}">`,
        `        <timeDuration id="${durationId}">PT4H</timeDuration>`,
        `      </timerEventDefinition>`,
        `    </boundaryEvent>`,
        `    <serviceTask id="${resolve}" name="Apply resolution" />`,
        `    <userTask id="${escalate}" name="Escalate to tier 2" />`,
        `    <endEvent id="${endResolved}" name="Resolved" />`,
        `    <endEvent id="${endEscalated}" name="Escalated" />`,
        `    <sequenceFlow id="${f1}" sourceRef="${start}" targetRef="${triage}" />`,
        `    <sequenceFlow id="${f2}" sourceRef="${triage}" targetRef="${resolve}" />`,
        `    <sequenceFlow id="${f3}" sourceRef="${resolve}" targetRef="${endResolved}" />`,
        `    <sequenceFlow id="${f4}" sourceRef="${slaTimer}" targetRef="${escalate}" />`,
        `    <sequenceFlow id="${f5}" sourceRef="${escalate}" targetRef="${endEscalated}" />`,
      ].join("\n");

      const di = [
        shapeXml(start, { x: 80, y: 120, width: 60, height: 60 }),
        shapeXml(triage, { x: 200, y: 100, width: 180, height: 100 }),
        shapeXml(slaTimer, { x: 290, y: 170, width: 60, height: 60 }),
        shapeXml(resolve, { x: 460, y: 100, width: 180, height: 100 }),
        shapeXml(escalate, { x: 460, y: 260, width: 180, height: 100 }),
        shapeXml(endResolved, { x: 720, y: 120, width: 60, height: 60 }),
        shapeXml(endEscalated, { x: 720, y: 280, width: 60, height: 60 }),
        edgeXml(f1, [
          [140, 150],
          [200, 150],
        ]),
        edgeXml(f2, [
          [380, 150],
          [460, 150],
        ]),
        edgeXml(f3, [
          [640, 150],
          [720, 150],
        ]),
        edgeXml(f4, [
          [350, 200],
          [400, 200],
          [400, 310],
          [460, 310],
        ]),
        edgeXml(f5, [
          [640, 310],
          [720, 310],
        ]),
      ].join("\n");

      return wrapProcess("Service request with escalation", body, di);
    }

    case "lanes": {
      const laneSetId = freshId("LaneSet");
      const laneRequester = freshId("Lane");
      const laneOps = freshId("Lane");
      const start = freshId("Start");
      const submit = freshId("Task");
      const split = freshId("Gateway");
      const provision = freshId("Task");
      const verify = freshId("Task");
      const join = freshId("Gateway");
      const confirm = freshId("Task");
      const end = freshId("End");
      const f1 = freshId("Flow");
      const f2 = freshId("Flow");
      const f3 = freshId("Flow");
      const f4 = freshId("Flow");
      const f5 = freshId("Flow");
      const f6 = freshId("Flow");
      const f7 = freshId("Flow");
      const f8 = freshId("Flow");

      const body = [
        `    <laneSet id="${laneSetId}">`,
        `      <lane id="${laneRequester}" name="Requester">`,
        `        <flowNodeRef>${start}</flowNodeRef>`,
        `        <flowNodeRef>${submit}</flowNodeRef>`,
        `        <flowNodeRef>${confirm}</flowNodeRef>`,
        `        <flowNodeRef>${end}</flowNodeRef>`,
        `      </lane>`,
        `      <lane id="${laneOps}" name="Operations">`,
        `        <flowNodeRef>${split}</flowNodeRef>`,
        `        <flowNodeRef>${provision}</flowNodeRef>`,
        `        <flowNodeRef>${verify}</flowNodeRef>`,
        `        <flowNodeRef>${join}</flowNodeRef>`,
        `      </lane>`,
        `    </laneSet>`,
        `    <startEvent id="${start}" name="Need identified" />`,
        `    <userTask id="${submit}" name="Submit order" />`,
        `    <parallelGateway id="${split}" />`,
        `    <serviceTask id="${provision}" name="Provision access" />`,
        `    <userTask id="${verify}" name="Verify compliance" />`,
        `    <parallelGateway id="${join}" />`,
        `    <userTask id="${confirm}" name="Confirm handover" />`,
        `    <endEvent id="${end}" name="Completed" />`,
        `    <sequenceFlow id="${f1}" sourceRef="${start}" targetRef="${submit}" />`,
        `    <sequenceFlow id="${f2}" sourceRef="${submit}" targetRef="${split}" />`,
        `    <sequenceFlow id="${f3}" sourceRef="${split}" targetRef="${provision}" />`,
        `    <sequenceFlow id="${f4}" sourceRef="${split}" targetRef="${verify}" />`,
        `    <sequenceFlow id="${f5}" sourceRef="${provision}" targetRef="${join}" />`,
        `    <sequenceFlow id="${f6}" sourceRef="${verify}" targetRef="${join}" />`,
        `    <sequenceFlow id="${f7}" sourceRef="${join}" targetRef="${confirm}" />`,
        `    <sequenceFlow id="${f8}" sourceRef="${confirm}" targetRef="${end}" />`,
      ].join("\n");

      const di = [
        shapeXml(
          laneRequester,
          { x: 60, y: 60, width: 1080, height: 180 },
          'isHorizontal="true"',
        ),
        shapeXml(
          laneOps,
          { x: 60, y: 240, width: 1080, height: 260 },
          'isHorizontal="true"',
        ),
        shapeXml(start, { x: 140, y: 120, width: 60, height: 60 }),
        shapeXml(submit, { x: 260, y: 100, width: 180, height: 100 }),
        shapeXml(split, { x: 320, y: 340, width: 60, height: 60 }),
        shapeXml(provision, { x: 460, y: 260, width: 180, height: 100 }),
        shapeXml(verify, { x: 460, y: 380, width: 180, height: 100 }),
        shapeXml(join, { x: 720, y: 340, width: 60, height: 60 }),
        shapeXml(confirm, { x: 780, y: 100, width: 180, height: 100 }),
        shapeXml(end, { x: 1020, y: 120, width: 60, height: 60 }),
        edgeXml(f1, [
          [200, 150],
          [260, 150],
        ]),
        edgeXml(f2, [
          [350, 200],
          [350, 340],
        ]),
        edgeXml(f3, [
          [380, 370],
          [420, 370],
          [420, 310],
          [460, 310],
        ]),
        edgeXml(f4, [
          [350, 400],
          [350, 430],
          [460, 430],
        ]),
        edgeXml(f5, [
          [640, 310],
          [680, 310],
          [680, 370],
          [720, 370],
        ]),
        edgeXml(f6, [
          [640, 430],
          [750, 430],
          [750, 400],
        ]),
        edgeXml(f7, [
          [750, 340],
          [750, 150],
          [780, 150],
        ]),
        edgeXml(f8, [
          [960, 150],
          [1020, 150],
        ]),
      ].join("\n");

      return wrapProcess("Cross-functional lane workflow", body, di);
    }
  }
}
